//! `klug check [products...] [--json]`, and the last phase of every `klug
//! setup` and `klug update`: is this machine what klug installed? For each
//! product selected here:
//!
//! 1. **one installed copy**: no other copy of its commands where a shell
//!    finds them, and (macOS) no other bundle of its app in /Applications,
//!    ~/Applications or klug's app folder;
//! 2. **what runs is what is installed**: each of its processes runs from
//!    the installed path, and is the installed build (src/check_running.rs:
//!    the product's own answer, or the kernel's `(deleted)`; "cannot tell"
//!    where there is no reliable signal, never a guess);
//! 3. **the folder in use is the new one**: an old folder beside
//!    `<root>/data/<t>` is named, with whether it looks in use; one that
//!    still holds the files while `<root>/data/<t>` is not there is named
//!    with the way to move it (moving old folders ended with the
//!    `last-migrate` tag, src/migrate.rs);
//! 4. **the installed version is the pin**.
//!
//! And once for the machine: `<root>/recovery.pub`, the recovery recipient
//! every product reads, is there when the old
//! `~/.config/dhishumb/recovery.pub` is.
//!
//! By hand it only reports: one line per product, and per finding a plain
//! line and one `fix:` line. Exit 0 when nothing is found, 1 when something
//! is ("cannot tell" alone is not a finding).
//!
//! At the end of setup and update ([`after_run`]) klug puts right what it
//! safely can ([`repair`]) and says in one line what it did:
//! - a leftover old folder of a product klug moved, or a stray app bundle
//!   or command klug can attribute to itself, is moved (one rename, same
//!   disk) to `<root>/aside/<t>-<date>-<time>/`, never deleted, once nothing
//!   of the product runs on it. No question;
//! - a missing `<root>/recovery.pub` is copied from the old one (its mode
//!   kept; the old one is never removed). No question;
//! - Tatami on Linux, the X session itself, is only ever switched in place
//!   by its installer (no question); Ply's plyd gets Ply's own restart
//!   question (src/plyrestart.rs), which says what ends;
//! - anything else that must quit or restart to be current is asked about
//!   once, in one question for all of them, saying for each whether it
//!   comes back where it was (Enter is yes only when every one does);
//!   KLUG_RESTART=yes|no answers for a script; away from a terminal
//!   nothing is restarted and the ending says what is owed;
//! - the rest (no permission, will not quit, another disk) is the owner's:
//!   the ending's `needs you`, with the command.
//!
//! The update's own exit code is kept: what the check leaves is in the
//! ending, not a failure of an update that installed what it should.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::Ctx;
use crate::check_running::{self, ermine_holder};
use crate::layout;
use crate::live;
use crate::manifest::{Manifest, Tenant};
use crate::probe::{DELETED, OTHER_DISK, Running};
use crate::registry::Registry;
use crate::summary::NEXT_CHECK;
use crate::util::{Result, expand, local_day, local_stamp, now_secs, tilde};

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// How long a product gets to answer "which version runs?".
pub const ASK_LIMIT: Duration = Duration::from_secs(3);
/// How long a product's own restart or quit may take.
pub const QUIT_LIMIT: Duration = Duration::from_secs(15);
/// At most this many entries are looked at per folder for its newest file.
const WALK_BUDGET: usize = 20_000;
/// Pre-answers the restart question (`yes` or `no`), for scripts.
pub const RESTART_ENV: &str = "KLUG_RESTART";

/// What klug can do about a finding by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Repair {
    /// Nothing: only the owner can (the `fix:` line).
    None,
    /// Move `path` aside, once the processes `after` are gone.
    Aside { path: PathBuf, after: Vec<u32> },
    /// Run the product's installer again: it switches the running one to
    /// the installed build in place (Tatami on Linux).
    Swap,
    /// Restart the running one onto the installed build.
    Restart(Restart),
    /// Copy `from` to `to` (a new file; `from`'s mode), never removing
    /// `from`: the recovery recipient.
    Copy { from: PathBuf, to: PathBuf },
}

/// A restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restart {
    pub pids: Vec<u32>,
    pub how: How,
}

/// How a product is restarted: always its own way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    /// launchd restarts its job from the installed path (`kickstart -k`,
    /// what Tatami's and Pluck's installers do on macOS).
    Launchd(String),
    /// The product's own restart command (`kludge server restart`, `pluck
    /// daemon restart`).
    Command(Vec<String>),
    /// Ermine's installer's way (`swap_out`, `start_ermine`): its windows
    /// saved as session `_upgrade` (when `save`), `ermine-cli call quit`
    /// to the Ermine on `dir` (None: its own folder's), wait, then `reopen`
    /// started again loading `_upgrade`. It is never killed.
    Ermine {
        cli: PathBuf,
        dir: Option<PathBuf>,
        reopen: PathBuf,
        save: bool,
    },
    /// Ply's own restart (src/plyrestart.rs): its own question.
    Ply,
}

/// One thing found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// What is wrong, plainly.
    pub what: String,
    /// The exact command to put it right by hand.
    pub fix: String,
    pub repair: Repair,
}

/// One product, checked.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    pub name: String,
    pub installed: Option<String>,
    /// When klug last installed it (the registry).
    pub installed_at: Option<i64>,
    pub pin: String,
    pub findings: Vec<Finding>,
    /// What klug cannot tell, and why.
    pub unknown: Vec<String>,
}

/// Bundle identifiers each product's app has had, and older app names
/// (Plyterm: products/ply/scripts/macapp.sh; Pyre.app before it,
/// install.sh. Ermine: xtask main.rs. Pluck: bundle-app.sh; Hoarder before
/// it, hoarder-lib.sh. Tatami: scripts/install.sh, from 1.10.0).
fn bundles(name: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match name {
        "ply" => (&["com.dhishumb.plyterm"], &["Pyre.app"]),
        "ermine" => (&["com.dhishumb.ermine"], &[]),
        "tatami" => (&["com.vgupta.tatami"], &[]),
        "pluck" => (
            &["com.dhishumb.pluck", "com.dhishumb.hoarder"],
            &["Hoarder.app"],
        ),
        _ => (&[], &[]),
    }
}

/// What a restart of `name` costs, for the question: (it comes back where
/// it was, the words). Read from each product: Ermine saves and reloads
/// its windows (install.sh `swap_out`; private tabs are never saved);
/// tatamid restores its layout from state.json (tatamid signals.rs) and
/// the windows are other apps'; Pluck's daemon comes back on its store, as
/// on every upgrade (install.sh `daemon restart`); Kludge's server restart
/// ends its sessions (install.sh `decide_restart`: "unsaved editor buffers
/// are lost"), so its default is no. Since kludge 8.11.1 its installer
/// leaves a server with sessions running under klug and this question is
/// the one place it is asked.
pub fn restart_cost(name: &str) -> (bool, &'static str) {
    match name {
        "ermine" => (true, "it reopens where it was; private tabs close"),
        "tatami" => (true, "windows stay; the layout comes back"),
        "pluck" => (true, "it comes back on its store; an open panel closes"),
        "kludge" => (false, "its sessions end; unsaved editor buffers are lost"),
        _ => (false, "what is open in it is lost"),
    }
}

// ---------------------------------------------------------------- command

/// `klug check [products...] [--json]`: read-only.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let (fl, names) = crate::flags(rest, &["--json"])?;
    let json = !fl.is_empty();
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open_read(&ctx.klug_home)?;
    let names = selected(ctx, &m, &reg, &names)?;
    let checked = gather(ctx, &m, &reg, &names);
    let found = checked.iter().any(|c| !c.findings.is_empty());
    if json {
        let rows: Vec<serde_json::Value> = checked.iter().map(to_json).collect();
        let s = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?;
        writeln!(out, "{s}").map_err(w)?;
    } else {
        if names.is_empty() {
            writeln!(
                out,
                "klug check: nothing is selected here (`./klug setup <products>`)"
            )
            .map_err(w)?;
        }
        show(out, &checked)?;
    }
    Ok(if found { 1 } else { 0 })
}

fn to_json(c: &Checked) -> serde_json::Value {
    serde_json::json!({
        "tenant": c.name,
        "installed": c.installed,
        "pinned": c.pin,
        "ok": c.findings.is_empty(),
        "findings": c.findings.iter().map(|f| serde_json::json!({
            "what": f.what,
            "fix": f.fix,
            "repair": match &f.repair {
                Repair::None => "none",
                Repair::Aside { .. } => "aside",
                Repair::Swap => "swap",
                Repair::Restart(_) => "restart",
                Repair::Copy { .. } => "copy",
            },
        })).collect::<Vec<_>>(),
        "cannot_tell": c.unknown,
    })
}

/// The lines: one per product when all is well, then each finding and its
/// fix, and what klug cannot tell.
pub fn show(out: &mut dyn Write, checked: &[Checked]) -> Result<()> {
    for c in checked {
        // The machine-wide row (the recovery recipient) has no version.
        let v = if c.pin.is_empty() {
            ""
        } else {
            c.installed.as_deref().unwrap_or("not installed")
        };
        if c.findings.is_empty() {
            writeln!(out, "{:<8} ok  {v}", c.name).map_err(w)?;
        } else {
            if v.is_empty() {
                writeln!(out, "{}:", c.name).map_err(w)?;
            } else {
                writeln!(out, "{:<8} {v}:", c.name).map_err(w)?;
            }
            for f in &c.findings {
                writeln!(out, "  {}", f.what).map_err(w)?;
                writeln!(out, "    fix: {}", f.fix).map_err(w)?;
            }
        }
        for u in &c.unknown {
            writeln!(out, "  cannot tell {u}").map_err(w)?;
        }
    }
    Ok(())
}

/// The products to check: those named, else every one selected here.
fn selected(ctx: &Ctx, m: &Manifest, reg: &Registry, names: &[String]) -> Result<Vec<String>> {
    for n in names {
        m.get(n)?;
    }
    let mut v = Vec::new();
    for n in m.names() {
        let t = m.get(&n)?;
        if !names.is_empty() {
            if names.contains(&n) {
                v.push(n);
            }
            continue;
        }
        let row = reg.tenant(&n)?;
        if t.selected_here(&ctx.os, row.as_ref().and_then(|r| r.selected)) {
            v.push(n);
        }
    }
    Ok(v)
}

// ---------------------------------------------------------------- gather

/// Checks each of `names`. Never fails: what it can't read is "cannot tell".
pub fn gather(ctx: &Ctx, m: &Manifest, reg: &Registry, names: &[String]) -> Vec<Checked> {
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    let procs = ctx.probe.own_processes();
    let mut v = Vec::new();
    for n in names {
        let Ok(t) = m.get(n) else {
            continue;
        };
        let row = reg.tenant(n).ok().flatten();
        let installed = live::installed_version(ctx, t);
        // Not installed and never chosen here (a klug.toml default): not
        // this machine's, as setup and update leave it.
        let chosen = row.as_ref().and_then(|r| r.selected) == Some(true);
        if installed.is_none() && !chosen {
            continue;
        }
        let mut c = Checked {
            name: n.clone(),
            installed,
            installed_at: row.and_then(|r| r.installed_at),
            pin: t.pin().to_string(),
            ..Checked::default()
        };
        let apps = app_copies(ctx, m, n, t, &app_dir);
        let bins = bin_copies(ctx, t, &app_dir);
        copies(ctx, &mut c, &apps, &bins, procs.as_deref());
        match procs.as_deref() {
            Some(ps) => {
                foreign(ctx, &mut c, t, &apps, ps, &app_dir);
                check_running::installed_build(ctx, &mut c, n, t, ps, &app_dir);
            }
            None => c
                .unknown
                .push(format!("what of {n} runs: the processes can't be listed")),
        }
        folder(ctx, reg, &mut c, n, t, procs.as_deref(), &app_dir);
        pin(&mut c, n, t);
        // Its next build is due: what that build needs and this machine
        // lacks, as setup and update's precheck says it (one function).
        if c.installed.as_deref() != Some(t.pin()) {
            for s in crate::precheck::product(ctx, n, t) {
                c.findings.push(Finding {
                    what: s.what,
                    fix: s.fix,
                    repair: Repair::None,
                });
            }
        }
        v.push(c);
    }
    if let Some(c) = recovery_pub(ctx) {
        v.push(c);
    }
    v
}

/// The recovery recipient: `<root>/recovery.pub` missing while the old
/// `~/.config/dhishumb/recovery.pub` is a file. Every product reads only
/// the first now (shared/klug-paths `recovery_pub`), so the old one is
/// copied there (its mode kept), never removed.
fn recovery_pub(ctx: &Ctx) -> Option<Checked> {
    let (old, new) = layout::recovery_pub(ctx);
    let old = old.filter(|o| o.is_file())?;
    if new.symlink_metadata().is_ok() {
        return None;
    }
    let h = &ctx.home;
    Some(Checked {
        name: "recovery.pub".to_string(),
        findings: vec![Finding {
            what: format!(
                "{} is not there, and {} is: the products read only the first, so their keys are not sealed to your recovery key",
                tilde(&new, h),
                tilde(&old, h)
            ),
            fix: format!("cp -p '{}' '{}'", old.display(), new.display()),
            repair: Repair::Copy {
                from: old.clone(),
                to: new,
            },
        }],
        ..Checked::default()
    })
}

/// [`Repair::Copy`]: `from` to a temp file beside `to` with `from`'s mode,
/// then renamed into place; never over an existing `to`.
fn copy_file(ctx: &Ctx, from: &Path, to: &Path) -> std::result::Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let h = &ctx.home;
    if to.symlink_metadata().is_ok() {
        return Err(format!("{} is there now", tilde(to, h)));
    }
    let mode = std::fs::metadata(from)
        .map_err(|e| format!("{}: {e}", tilde(from, h)))?
        .permissions()
        .mode()
        & 0o777;
    let bytes = std::fs::read(from).map_err(|e| format!("{}: {e}", tilde(from, h)))?;
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", tilde(dir, h)))?;
    }
    let tmp = to.with_file_name(format!(".recovery.pub.{}", std::process::id()));
    let r = (|| {
        std::fs::write(&tmp, &bytes)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::hard_link(&tmp, to)
    })();
    let _ = std::fs::remove_file(&tmp);
    r.map_err(|e| format!("{}: {e}", tilde(to, h)))?;
    Ok(format!(
        "recovery.pub: copied {} to {} (mode {mode:o}; the old one is kept)",
        tilde(from, h),
        tilde(to, h)
    ))
}

/// Whether `p` is a place this run may look at for copies or change: any
/// place on a real run; under a scratch run (KLUG_SCRATCH=1) only the
/// scratch HOME and klug's root. A scratch HOME on the user's Mac shares
/// /Applications, /usr/local/bin and /opt/homebrew/bin with the user, and
/// the copies there are the user's real ones, never a scratch run's
/// strays: found there, their bundles were "klug's" and would have been
/// moved into the scratch root's aside folder.
fn scratch_may_touch(ctx: &Ctx, p: &Path) -> bool {
    !layout::scratch(ctx) || p.starts_with(&ctx.home) || p.starts_with(&ctx.klug_home)
}

/// A copy of the product found outside where klug installs it.
#[derive(Clone, Debug)]
struct Stray {
    path: PathBuf,
    /// klug put it there once (klug.toml's `leftovers`, or an app klug
    /// installs): klug may move it.
    ours: bool,
}

/// The bundles of the product's apps in each app folder klug knows (by
/// name, older names, and bundle id): (klug's, the others). macOS only.
fn app_copies(
    ctx: &Ctx,
    m: &Manifest,
    name: &str,
    t: &Tenant,
    app_dir: &Path,
) -> Vec<(PathBuf, Vec<Stray>)> {
    if ctx.os != "macos" {
        return Vec::new();
    }
    let mut dirs: Vec<PathBuf> = m.app_dirs().iter().map(|d| expand(d, &ctx.home)).collect();
    if !dirs.iter().any(|d| d == app_dir) {
        dirs.push(app_dir.to_path_buf());
    }
    dirs.retain(|d| scratch_may_touch(ctx, d));
    let (ids, old_names) = bundles(name);
    let mut v = Vec::new();
    for a in &t.apps {
        let installed = layout::path(ctx, a, app_dir);
        let Some(file) = installed.file_name().map(|f| f.to_os_string()) else {
            continue;
        };
        let mut others: Vec<Stray> = Vec::new();
        for d in &dirs {
            let Ok(rd) = std::fs::read_dir(d) else {
                continue;
            };
            let mut found: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            found.sort();
            for p in found {
                let Some(f) = p.file_name() else {
                    continue;
                };
                // `.Ermine.app.prev` and friends are migrate's cleanup's.
                if p == installed
                    || p.extension().is_none_or(|x| x != "app")
                    || f.to_string_lossy().starts_with('.')
                {
                    continue;
                }
                let hit = f == file
                    || old_names.iter().any(|o| f == *o)
                    || bundle_id(&p).is_some_and(|id| ids.contains(&id.as_str()));
                // A shell klug emptied (its Contents moved aside where the
                // folder around it is not ours to change) opens nothing.
                if hit && p.join("Contents").is_dir() && !others.iter().any(|s| s.path == p) {
                    others.push(Stray {
                        path: p,
                        ours: true,
                    });
                }
            }
        }
        v.push((installed, others));
    }
    v
}

/// An XML Info.plist's CFBundleIdentifier (a binary one gives None).
fn bundle_id(app: &Path) -> Option<String> {
    let text = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
    let after = &text[text.find("<key>CFBundleIdentifier</key>")? + 29..];
    let start = after.find("<string>")? + 8;
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim().to_string())
}

/// The other copies of each of the product's commands where a shell finds
/// them: the PATH, and the usual places (~/.local/bin, ~/bin, ~/.cargo/bin,
/// and on a real run /usr/local/bin and /opt/homebrew/bin). A link to the
/// installed one is the installed one.
fn bin_copies(ctx: &Ctx, t: &Tenant, app_dir: &Path) -> Vec<(PathBuf, Vec<Stray>)> {
    let mut dirs: Vec<PathBuf> = ctx
        .var("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .filter(|d| d.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    for d in ["~/.local/bin", "~/bin", "~/.cargo/bin"] {
        dirs.push(expand(d, &ctx.home));
    }
    if !ctx.isolated {
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    dirs.retain(|d| {
        let new = !seen.contains(d) && scratch_may_touch(ctx, d);
        seen.push(d.clone());
        new
    });
    let leftovers: Vec<PathBuf> = t
        .leftovers
        .iter()
        .map(|l| layout::path(ctx, l, app_dir))
        .collect();
    let mut v = Vec::new();
    for b in &t.binaries {
        let installed = layout::path(ctx, b, app_dir);
        let Some(file) = installed.file_name() else {
            continue;
        };
        let real = installed.canonicalize().ok();
        let mut others: Vec<Stray> = Vec::new();
        for d in &dirs {
            let p = d.join(file);
            if p == installed || !p.is_file() || others.iter().any(|s| s.path == p) {
                continue;
            }
            if real.is_some() && p.canonicalize().ok() == real {
                continue;
            }
            others.push(Stray {
                ours: leftovers.contains(&p),
                path: p,
            });
        }
        v.push((installed, others));
    }
    v
}

/// Whether `exe` (a process's) is `path`, or inside the bundle `path`.
fn runs_from(exe: &str, path: &Path) -> bool {
    let exe = exe.strip_suffix(DELETED).unwrap_or(exe);
    let p = Path::new(exe);
    p == path || (path.extension().is_some_and(|x| x == "app") && p.starts_with(path))
}

/// The processes running `path` (a binary, or anything in a bundle).
fn pids_of(procs: Option<&[Running]>, path: &Path) -> Vec<u32> {
    procs
        .unwrap_or_default()
        .iter()
        .filter(|p| runs_from(&p.exe, path))
        .map(|p| p.pid)
        .collect()
}

/// The first question: other copies. One is moved aside by klug only when
/// klug can tell it is one of its own (an app it installs, a leftover
/// klug.toml names) and its folder is writable; any other is only named.
fn copies(
    ctx: &Ctx,
    c: &mut Checked,
    apps: &[(PathBuf, Vec<Stray>)],
    bins: &[(PathBuf, Vec<Stray>)],
    procs: Option<&[Running]>,
) {
    let h = &ctx.home;
    let aside = aside_dir(ctx, &c.name);
    for (installed, others) in apps.iter().chain(bins) {
        let app = installed.extension().is_some_and(|x| x == "app");
        for s in others {
            let pids = pids_of(procs, &s.path);
            let parent = s.path.parent().unwrap_or(Path::new("/"));
            let writable = ctx.probe.writable(parent);
            let what = if app {
                format!(
                    "a second {} is at {}{}; klug's is {}",
                    file_name(&s.path),
                    tilde(&s.path, h),
                    if pids.is_empty() {
                        String::new()
                    } else {
                        format!(" (running, pid {})", join(&pids))
                    },
                    tilde(installed, h)
                )
            } else {
                format!(
                    "another `{}` is at {}{}; klug's is {}",
                    file_name(&s.path),
                    tilde(&s.path, h),
                    if first_on_path(ctx, &s.path, installed) {
                        ", ahead of klug's on PATH"
                    } else {
                        ""
                    },
                    tilde(installed, h)
                )
            };
            // In a folder this user cannot change (/Applications without
            // admin rights) a bundle the user owns is emptied instead:
            // its Contents moved aside, the shell left, which opens nothing.
            let inner = s.path.join("Contents");
            let hollow = app
                && s.ours
                && !writable
                && ctx.probe.writable(&s.path)
                && ctx.probe.writable(&inner);
            let by_hand = if hollow {
                let to = aside.join(file_name(&s.path));
                format!(
                    "mkdir -p '{}' && mv '{}' '{}/'",
                    to.display(),
                    inner.display(),
                    to.display()
                )
            } else if s.ours && writable {
                format!("mv '{}' '{}/'", s.path.display(), aside.display())
            } else if s.ours {
                format!(
                    "ask an administrator to remove it (klug cannot, and neither can you without admin rights): sudo mv '{}' '{}/'",
                    s.path.display(),
                    aside.display()
                )
            } else {
                format!(
                    "mv '{}' '{}.aside'   (if it is an old {}; klug did not put it there)",
                    s.path.display(),
                    s.path.display(),
                    c.name
                )
            };
            let fix = if pids.is_empty() {
                by_hand
            } else {
                format!("quit it (pid {}), then {by_hand}", join(&pids))
            };
            let repair = if s.ours && (writable || hollow) && procs.is_some() {
                Repair::Aside {
                    path: if hollow { inner } else { s.path.clone() },
                    after: pids,
                }
            } else {
                Repair::None
            };
            c.findings.push(Finding { what, fix, repair });
        }
    }
}

/// Whether `stray`'s folder comes before `installed`'s on the PATH.
fn first_on_path(ctx: &Ctx, stray: &Path, installed: &Path) -> bool {
    let Some(path) = ctx.var("PATH") else {
        return false;
    };
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let at = |p: &Path| p.parent().and_then(|d| dirs.iter().position(|x| x == d));
    match (at(stray), at(installed)) {
        (Some(a), Some(b)) => a < b,
        (Some(_), None) => true,
        _ => false,
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn join(pids: &[u32]) -> String {
    pids.iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Where a run puts what it moves aside for `name`:
/// `<root>/aside/<name>-<YYYY-MM-DD>-<HHMM>`.
pub fn aside_dir(ctx: &Ctx, name: &str) -> PathBuf {
    let stamp = local_stamp(now_secs());
    let day = stamp.get(..10).unwrap_or("0000-00-00");
    let hm: String = stamp
        .get(11..16)
        .unwrap_or("00:00")
        .chars()
        .filter(|c| *c != ':')
        .collect();
    ctx.klug_home
        .join("aside")
        .join(format!("{name}-{day}-{hm}"))
}

// ---------------------------------------------------------------- running

/// The second question, first part: the product running from another app
/// copy than klug's. Ermine is
/// quit its own way and klug's opened; any other is named.
fn foreign(
    ctx: &Ctx,
    c: &mut Checked,
    t: &Tenant,
    apps: &[(PathBuf, Vec<Stray>)],
    procs: &[Running],
    app_dir: &Path,
) {
    let h = &ctx.home;
    for (installed, others) in apps {
        for s in others {
            let pids = pids_of(Some(procs), &s.path);
            if pids.is_empty() {
                continue;
            }
            let how = (c.name == "ermine")
                .then(|| {
                    let cli = t
                        .binaries
                        .iter()
                        .map(|b| layout::path(ctx, b, app_dir))
                        .find(|p| p.file_name().is_some_and(|f| f == "ermine-cli"))?;
                    // The folder it holds: its socket is named after it.
                    let dir = layout::layout(ctx, "ermine").and_then(|l| {
                        l.old
                            .iter()
                            .map(|o| o.path.clone())
                            .chain(std::iter::once(l.new.clone()))
                            .find(|d| ermine_holder(d).is_some_and(|p| pids.contains(&p)))
                    });
                    Some(How::Ermine {
                        cli,
                        dir,
                        reopen: installed.join("Contents/MacOS/ermine"),
                        save: false,
                    })
                })
                .flatten();
            c.findings.push(Finding {
                what: format!(
                    "{} runs from {} (pid {}), not from klug's {}",
                    c.name,
                    tilde(&s.path, h),
                    join(&pids),
                    tilde(installed, h)
                ),
                fix: format!(
                    "quit {} (pid {}), then open {}",
                    c.name,
                    join(&pids),
                    tilde(installed, h)
                ),
                repair: match how {
                    Some(how) => Repair::Restart(Restart { pids, how }),
                    None => Repair::None,
                },
            });
        }
    }
}

// ---------------------------------------------------------------- folder

/// The newest modification time under `dir` (itself included), looking at
/// [`WALK_BUDGET`] entries at most: (newest, whether all were seen).
pub fn newest(dir: &Path) -> (Option<i64>, bool) {
    use std::os::unix::fs::MetadataExt;
    let mut best: Option<i64> = None;
    let mut seen = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(md) = d.symlink_metadata() {
            best = best.max(Some(md.mtime()));
        }
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > WALK_BUDGET {
                return (best, false);
            }
            let Ok(md) = e.path().symlink_metadata() else {
                continue;
            };
            best = best.max(Some(md.mtime()));
            if md.is_dir() {
                stack.push(e.path());
            }
        }
    }
    (best, true)
}

/// The third question: an old folder beside the new one. The product uses the new
/// one (every product finds its folder through klug-paths' `data_dir`:
/// the new one once it is there). klug moves the old one aside only for a
/// product it moved itself (it knows when), once nothing that may be on it
/// runs; else it only names it.
fn folder(
    ctx: &Ctx,
    reg: &Registry,
    c: &mut Checked,
    name: &str,
    t: &Tenant,
    procs: Option<&[Running]>,
    app_dir: &Path,
) {
    let Some(l) = layout::layout(ctx, name) else {
        return;
    };
    let present = l.present();
    if present.is_empty() {
        return;
    }
    let h = &ctx.home;
    if !l.new_exists() {
        // Never moved: the product starts on an empty new folder, and
        // moving old folders ended (src/migrate.rs). Only the owner can.
        let shown: Vec<String> = present.iter().map(|p| tilde(p, h)).collect();
        let new = tilde(&l.new, h);
        c.findings.push(Finding {
            what: format!(
                "{name}'s files are still in {} and {new} is not there: {name} uses {new}, so it starts empty",
                shown.join(" + ")
            ),
            fix: crate::migrate::ended_line(name),
            repair: Repair::None,
        });
        return;
    }
    let new_shown = tilde(&l.new, h);
    let moved = crate::cleanup::moved_at(reg, name, &l.new).ok().flatten();
    let (new_newest, _) = newest(&l.new);
    let day = |s: Option<i64>| s.map(local_day).unwrap_or_else(|| "?".to_string());
    for old in &present {
        let shown = tilde(old, h);
        let on_it = procs.map(|ps| suspects(ctx, c, name, t, ps, app_dir, old));
        let (old_newest, all) = newest(old);
        let mut why: Vec<String> = Vec::new();
        if let (Some(o), Some(m)) = (old_newest, moved)
            && o > m
        {
            why.push(format!(
                "it changed on {} after klug moved {name} on {}",
                day(old_newest),
                day(moved)
            ));
        }
        if let (Some(o), Some(n)) = (old_newest, new_newest)
            && o > n
        {
            why.push(format!(
                "its newest file ({}) is newer than anything in {new_shown} ({})",
                day(old_newest),
                day(new_newest)
            ));
        }
        if let Some(p) = on_it.as_ref().filter(|p| !p.is_empty()) {
            why.push(format!("{name} may be running on it (pid {})", join(p)));
        }
        let looks = if why.is_empty() {
            format!(
                "looks like a leftover: nothing in it changed since {}{}",
                day(old_newest),
                if all { "" } else { " (as far as klug looked)" }
            )
        } else {
            format!("looks in use: {}", why.join("; "))
        };
        let aside = aside_dir(ctx, name);
        let quit = match on_it.as_deref() {
            Some([]) | None => String::new(),
            Some(p) => format!("quit {name} (pid {}), then ", join(p)),
        };
        let repair = match (&on_it, moved) {
            (Some(after), Some(_)) => Repair::Aside {
                path: old.clone(),
                after: after.clone(),
            },
            _ => Repair::None,
        };
        c.findings.push(Finding {
            what: format!(
                "{shown} is there beside {new_shown} and {looks}. {name} uses {new_shown}"
            ),
            fix: format!("{quit}mv '{}' '{}/'", old.display(), aside.display()),
            repair,
        });
    }
}

/// The product's processes that may be on the old folder `old`: one
/// running from another copy, or an older build (a finding above names
/// it), Ermine's holder of its profile lock there, or (Linux) one whose
/// working folder is in it.
fn suspects(
    ctx: &Ctx,
    c: &Checked,
    name: &str,
    t: &Tenant,
    procs: &[Running],
    app_dir: &Path,
    old: &Path,
) -> Vec<u32> {
    let alive = |pid: u32| procs.iter().any(|p| p.pid == pid);
    let mut v: Vec<u32> = Vec::new();
    for f in &c.findings {
        match &f.repair {
            Repair::Restart(r) => v.extend(&r.pids),
            Repair::Swap => v.extend(check_running::product_pids(ctx, name, t, procs, app_dir)),
            Repair::Aside { after, .. } => v.extend(after),
            Repair::None | Repair::Copy { .. } => {}
        }
    }
    if name == "ermine"
        && let Some(p) = ermine_holder(old).filter(|p| alive(*p))
    {
        v.push(p);
    }
    for p in procs {
        if p.cwd.as_ref().is_some_and(|d| d.starts_with(old))
            && check_running::is_product(ctx, name, t, &p.exe, app_dir)
        {
            v.push(p.pid);
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

// ---------------------------------------------------------------- pin

/// The fourth question: the installed version is the pin.
fn pin(c: &mut Checked, name: &str, t: &Tenant) {
    match &c.installed {
        None => c.findings.push(Finding {
            what: format!(
                "{name} is selected here but not installed (pin {})",
                t.pin()
            ),
            fix: format!("./klug setup {name}"),
            repair: Repair::None,
        }),
        Some(v) if v != t.pin() => c.findings.push(Finding {
            what: format!("{name} {v} is installed; the pin is {}", t.pin()),
            fix: "./klug update".to_string(),
            repair: Repair::None,
        }),
        _ => {}
    }
}

// ---------------------------------------------------------------- repair

/// What [`repair`] did and left.
#[derive(Debug, Default)]
pub struct Repaired {
    /// One line each: what was put right.
    pub done: Vec<String>,
    /// Products whose installer runs again to switch what runs in place.
    pub swap: Vec<String>,
    /// Ply's daemons on an older build, for Ply's own restart.
    pub ply: Vec<u32>,
    /// Still the owner's: (what, the command).
    pub left: Vec<(String, String)>,
}

/// Puts right what it safely can, in order: what needs nothing to quit;
/// then one question for every restart; then what was waiting on those.
pub fn repair(ctx: &Ctx, out: &mut dyn Write, checked: &[Checked]) -> Result<Repaired> {
    let mut r = Repaired::default();
    let mut restarts: Vec<(&Checked, &Finding, &Restart)> = Vec::new();
    let mut waiting: Vec<(&Checked, &Finding, &Path, &[u32])> = Vec::new();
    for c in checked {
        for f in &c.findings {
            match &f.repair {
                Repair::None => r.left.push((f.what.clone(), f.fix.clone())),
                Repair::Swap => {
                    if !r.swap.contains(&c.name) {
                        r.swap.push(c.name.clone());
                    }
                }
                Repair::Restart(Restart {
                    pids,
                    how: How::Ply,
                }) => r.ply.extend(pids),
                Repair::Restart(x) => restarts.push((c, f, x)),
                Repair::Aside { path, after } if after.is_empty() => {
                    aside(ctx, out, &mut r, c, f, path)?;
                }
                Repair::Aside { path, after } => waiting.push((c, f, path, after)),
                Repair::Copy { from, to } => match copy_file(ctx, from, to) {
                    Ok(line) => {
                        writeln!(out, "  {line}").map_err(w)?;
                        r.done.push(line);
                    }
                    Err(why) => r
                        .left
                        .push((format!("{} (not copied: {why})", f.what), f.fix.clone())),
                },
            }
        }
    }
    let gone = if restarts.is_empty() {
        Vec::new()
    } else {
        restart(ctx, out, &mut r, &restarts)?
    };
    for (c, f, path, after) in waiting {
        if after.iter().all(|p| gone.contains(p)) {
            aside(ctx, out, &mut r, c, f, path)?;
        } else if !r.left.iter().any(|(w, _)| *w == f.what) {
            r.left.push((
                format!("{} (not moved: {} still runs on it)", f.what, c.name),
                f.fix.clone(),
            ));
        }
    }
    Ok(r)
}

/// Whether the answer to the restart question is yes; None when there is
/// no one to ask (not a terminal, no KLUG_RESTART).
fn restart_answer(ctx: &Ctx, out: &mut dyn Write, question: &str, default: bool) -> Option<bool> {
    if let Some(a) = ctx.var(RESTART_ENV) {
        return Some(matches!(a.to_ascii_lowercase().as_str(), "y" | "yes" | "1"));
    }
    if !ctx.answers.terminal() {
        return None;
    }
    let a = ctx.ask(out, question)?.to_ascii_lowercase();
    Some(match a.as_str() {
        "y" | "yes" => true,
        "" => default,
        _ => false,
    })
}

/// The one question for every restart, then each, its own way. Returns
/// the pids that are gone.
fn restart(
    ctx: &Ctx,
    out: &mut dyn Write,
    r: &mut Repaired,
    restarts: &[(&Checked, &Finding, &Restart)],
) -> Result<Vec<u32>> {
    let mut names: Vec<&str> = Vec::new();
    for (c, _, _) in restarts {
        if !names.contains(&c.name.as_str()) {
            names.push(&c.name);
        }
    }
    let keeps = names.iter().all(|n| restart_cost(n).0);
    writeln!(
        out,
        "  to be current, klug would restart {}:",
        names.join(", ")
    )
    .map_err(w)?;
    for (c, f, _) in restarts {
        writeln!(
            out,
            "    {}: {} ({})",
            c.name,
            f.what,
            restart_cost(&c.name).1
        )
        .map_err(w)?;
    }
    let verb = ctx.run.borrow().verb().to_string();
    let question = format!(
        "  Restart {} now? {}",
        names.join(", "),
        if keeps { "[Y/n] " } else { "[y/N] " }
    );
    let answer = restart_answer(ctx, out, &question, keeps);
    if answer != Some(true) {
        writeln!(
            out,
            "  {}; nothing was restarted",
            match answer {
                None => format!(
                    "klug is not at a terminal, so it asks nothing ({RESTART_ENV}=yes answers for a script)"
                ),
                _ => "not restarted (you said no)".to_string(),
            }
        )
        .map_err(w)?;
        for (c, f, _) in restarts {
            r.left.push((
                format!("{}: restart owed: {}", c.name, f.what),
                format!("./klug {verb}   (at a terminal; answer yes to restart)"),
            ));
        }
        return Ok(Vec::new());
    }
    let mut env = ctx.child_vars();
    env.extend(crate::install::session_env(ctx));
    let mut gone: Vec<u32> = Vec::new();
    for (c, f, x) in restarts {
        let h = &ctx.home;
        let ok: std::result::Result<String, String> = match &x.how {
            How::Launchd(label) => ctx
                .probe
                .kickstart(label)
                .map(|_| format!("{}: restarted by launchd ({label})", c.name)),
            How::Command(argv) => match ctx.probe.run_bounded(argv, &env, QUIT_LIMIT * 2) {
                Some(_) => Ok(format!("{}: restarted (`{}`)", c.name, shown(argv, h))),
                None => Err(format!(
                    "`{}` failed or did not finish within {}s",
                    shown(argv, h),
                    (QUIT_LIMIT * 2).as_secs()
                )),
            },
            How::Ermine {
                cli,
                dir,
                reopen,
                save,
            } => ermine(ctx, &env, &x.pids, cli, dir.as_deref(), reopen, *save),
            How::Ply => continue,
        };
        match ok {
            Ok(line) => {
                writeln!(out, "  {line}").map_err(w)?;
                r.done.push(line);
                gone.extend(&x.pids);
            }
            Err(why) => r.left.push((
                format!("{}: {} (not restarted: {why})", c.name, f.what),
                f.fix.clone(),
            )),
        }
    }
    Ok(gone)
}

fn shown(argv: &[String], home: &Path) -> String {
    argv.iter()
        .map(|a| tilde(Path::new(a), home))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Ermine's own restart (its installer's `swap_out` and `start_ermine`).
fn ermine(
    ctx: &Ctx,
    env: &[(String, String)],
    pids: &[u32],
    cli: &Path,
    dir: Option<&Path>,
    reopen: &Path,
    save: bool,
) -> std::result::Result<String, String> {
    let h = &ctx.home;
    let mut env = env.to_vec();
    if let Some(d) = dir {
        env.push(("ERMINE_DIR".to_string(), d.display().to_string()));
    }
    let cli_s = cli.display().to_string();
    let call = |args: &[&str], limit: Duration| {
        let mut argv = vec![cli_s.clone()];
        argv.extend(args.iter().map(|s| s.to_string()));
        ctx.probe.run_bounded(&argv, &env, limit)
    };
    if save
        && call(
            &[":session-save --force --quiet _upgrade"],
            Duration::from_secs(10),
        )
        .is_none()
    {
        return Err("it could not save its windows, so it was left running".to_string());
    }
    // `quit` closes the socket at once, so its answer may never come; the
    // pids tell.
    let _ = call(&["call", "quit"], Duration::from_secs(5));
    if !ctx.probe.wait_gone(pids, QUIT_LIMIT) {
        return Err(format!(
            "it did not quit within {}s and was not killed{}",
            QUIT_LIMIT.as_secs(),
            if save {
                "; its windows are saved: `ermine ':session-load --force --delete _upgrade'`"
            } else {
                ""
            }
        ));
    }
    let mut start_env = vec![
        ("ERMINE_NEW_INSTANCE".to_string(), "1".to_string()),
        ("ERMINE_FOREGROUND".to_string(), "1".to_string()),
    ];
    start_env.extend(ctx.child_vars());
    start_env.extend(crate::install::session_env(ctx));
    let args: Vec<String> = if save {
        vec![":session-load --force --temp --delete _upgrade".to_string()]
    } else {
        Vec::new()
    };
    ctx.probe
        .start(reopen, &args, &start_env)
        .map_err(|e| format!("it quit, but did not open again ({e})"))?;
    Ok(format!(
        "ermine: quit (pid {}) and opened again from {}{}",
        join(pids),
        tilde(reopen, h),
        if save { ", where it was" } else { "" }
    ))
}

/// Moves `path` into the product's aside folder, one rename on one disk.
fn aside(
    ctx: &Ctx,
    out: &mut dyn Write,
    r: &mut Repaired,
    c: &Checked,
    f: &Finding,
    path: &Path,
) -> Result<()> {
    let h = &ctx.home;
    if !scratch_may_touch(ctx, path) {
        r.left.push((
            format!(
                "{} (not moved: a scratch run changes nothing outside its HOME)",
                f.what
            ),
            f.fix.clone(),
        ));
        return Ok(());
    }
    let dir = aside_dir(ctx, &c.name);
    // Under the home, the path below it is kept (Tatami's two old folders
    // are both called `tatami`); anywhere else its name.
    // An emptied bundle's Contents keeps the bundle's name above it.
    let shell = path
        .parent()
        .filter(|p| path.ends_with("Contents") && p.extension().is_some_and(|x| x == "app"));
    let rel = match shell {
        Some(p) => PathBuf::from(file_name(p)).join("Contents"),
        None => path
            .strip_prefix(h)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| PathBuf::from(file_name(path))),
    };
    let to = dir.join(&rel);
    let made = match to.parent() {
        Some(p) => std::fs::create_dir_all(p).map_err(|e| e.to_string()),
        None => Ok(()),
    };
    let _ = crate::util::set_mode(&ctx.klug_home.join("aside"), 0o700);
    match made.and_then(|_| ctx.probe.rename(path, &to)) {
        Ok(()) => {
            let uses = layout::layout(ctx, &c.name)
                .filter(|l| l.old.iter().any(|o| o.path == path))
                .map(|l| format!("; {} uses {}", c.name, tilde(&l.new, h)))
                .unwrap_or_default();
            let uses = match shell {
                Some(p) => format!("; the empty {} left there opens nothing", file_name(p)),
                None => uses,
            };
            let line = format!(
                "{}: moved {} to {}{uses}",
                c.name,
                tilde(path, h),
                tilde(&to, h)
            );
            writeln!(out, "  {line}").map_err(w)?;
            r.done.push(line);
        }
        Err(e) => {
            // Nothing half-made is left behind: the empty folders made
            // for it, up to the aside folder itself.
            let mut at = to.parent();
            while let Some(d) = at.filter(|d| d.starts_with(&dir)) {
                if std::fs::remove_dir(d).is_err() {
                    break;
                }
                at = d.parent();
            }
            let why = if e == OTHER_DISK {
                format!(
                    "{} is on another disk than {}",
                    tilde(path, h),
                    tilde(&ctx.klug_home, h)
                )
            } else {
                e
            };
            r.left
                .push((format!("{} (not moved: {why})", f.what), f.fix.clone()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- the end

/// What the closing check leaves for its caller to do: products whose
/// installer switches what runs in place, and Ply's stale daemons.
#[derive(Debug, Default)]
pub struct Followup {
    pub swap: Vec<String>,
    pub ply: Vec<u32>,
}

/// The closing check of setup and update: check; unless `no_repair`, put
/// right what is safe. What remains goes into the ending. Never fails the
/// run.
pub fn after_run(ctx: &Ctx, out: &mut dyn Write, names: &[String], no_repair: bool) -> Followup {
    let mut next = Followup::default();
    let (Ok(m), Ok(reg)) = (
        Manifest::load(&ctx.repo),
        Registry::open_read(&ctx.klug_home),
    ) else {
        let _ = writeln!(out, "  check: could not read klug.toml or the registry");
        return next;
    };
    let checked = gather(ctx, &m, &reg, names);
    let found: usize = checked.iter().map(|c| c.findings.len()).sum();
    if found == 0 {
        let _ = writeln!(
            out,
            "  every selected product: one copy, running what is installed, in its new folder, at its pin"
        );
        for c in &checked {
            for u in &c.unknown {
                let _ = writeln!(out, "  {}: cannot tell {u}", c.name);
            }
        }
        return next;
    }
    let _ = show(out, &checked);
    if no_repair {
        let _ = writeln!(out, "  --no-repair: nothing was changed");
        let left: Vec<(String, String)> = checked
            .iter()
            .flat_map(|c| c.findings.iter().map(|f| (f.what.clone(), f.fix.clone())))
            .collect();
        leave(ctx, &left);
        return next;
    }
    match repair(ctx, out, &checked) {
        Ok(r) => {
            {
                let mut run = ctx.run.borrow_mut();
                for d in &r.done {
                    run.repaired(d);
                }
            }
            leave(ctx, &r.left);
            next.swap = r.swap;
            next.ply = r.ply;
        }
        Err(e) => {
            let _ = writeln!(out, "  check: could not repair ({e})");
        }
    }
    next
}

/// A plyd on an older build than the installed one: Ply's own restart
/// (src/plyrestart.rs), its own question (default no: the programs in its
/// shells end), exactly as when Ply's installer asks for it. On a yes the
/// installer runs as `--upgrade` with the Keychain grant and proves the new
/// plyd reads the key before anything stops.
pub fn restart_ply(ctx: &Ctx, out: &mut dyn Write, pids: &[u32]) -> Result<()> {
    let [pid] = pids else {
        ctx.run.borrow_mut().need(&format!(
            "ply: {} plyd processes run an older build (pids {}); Ply restarts one at a time: quit Plyterm, then `./klug {}`",
            pids.len(),
            join(pids),
            ctx.run.borrow().verb()
        ));
        return Ok(());
    };
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open(&ctx.klug_home)?;
    let t = m.get("ply")?;
    let dir = ctx.repo.join("products").join("ply");
    let logs = ctx
        .klug_home
        .join("logs")
        .join(format!("check-{}", now_secs()));
    crate::util::private_dir(&logs)?;
    let log = logs.join("ply.log");
    let names = vec!["ply".to_string()];
    let grants = crate::grant::begin(ctx, out, &m, &reg, &names);
    let mut env = crate::install::installer_env(ctx, &m, &reg, false)?;
    if let Some(g) = &grants {
        env.extend(g.env());
    }
    let step = crate::plyrestart::Step {
        m: &m,
        reg: &reg,
        t,
        dir: &dir,
        log: &log,
        env: &env,
        grants: grants.as_ref(),
        install: t.command(true).to_vec(),
    };
    let refusal = crate::plyrestart::Refusal {
        pid: *pid,
        shells: None,
        why: "it runs an older build than the installed one".to_string(),
    };
    match crate::plyrestart::handle(ctx, out, &step, &refusal)? {
        crate::plyrestart::Outcome::Restarted => {
            crate::install::record_ok(ctx, &reg, "ply", t, t.pin())?;
            ctx.run
                .borrow_mut()
                .repaired("ply: restarted on the installed build");
        }
        // Ply's own words are in the ending already.
        crate::plyrestart::Outcome::Declined => {}
        crate::plyrestart::Outcome::Failed(why) => {
            ctx.run.borrow_mut().need(&format!("ply: {why}"));
        }
    }
    drop(grants);
    Ok(())
}

/// What is still the owner's, into the ending.
fn leave(ctx: &Ctx, left: &[(String, String)]) {
    let mut run = ctx.run.borrow_mut();
    for (what, fix) in left {
        // Already said as it is (a product setup/update left alone because
        // its files are still in its old folder: the fix is that line).
        if run.has_need(fix) {
            continue;
        }
        run.need(&format!("{what}; fix: {fix}"));
    }
    // klug again, when that is the way (a restart to say yes to), else
    // the first command.
    if let Some((_, fix)) = left
        .iter()
        .find(|(_, f)| f.starts_with("./klug"))
        .or(left.first())
    {
        run.next(NEXT_CHECK, fix);
    }
}
