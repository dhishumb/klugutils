//! Moving a product's old folder into `<root>/data/<t>` has ended: it
//! ended with the klugutils tag `last-migrate`. `klug migrate` and `klug
//! plan migrate` say so and change nothing ([`ENDED`]); `setup`, `update`
//! and `install` leave a product whose files are still in its old folder
//! (an old folder is a real folder there, `data/<t>` is not) alone, with a
//! `needs you:` line ([`unmoved`], [`ended_line`]), and carry on with the
//! others. Every installer's `--migrate` refuses the same way.
//!
//! What stays: [`detect`] (which product has both folders, for setup's
//! `NEW_WINS` rule), the release check, and Ply's old-folder symlink
//! (`~/.ply -> data/ply`, kept by machines migrated before), which update
//! still offers to remove once plyd says no shell from before is left.

use std::io::Write;
use std::path::PathBuf;

use crate::Ctx;
use crate::install::session_env;
use crate::layout::{self, Layout, MIGRATE_ORDER};
use crate::live::{Info, git};
use crate::manifest::Manifest;
use crate::registry::Registry;
use crate::util::{Result, local_date, tilde};

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// The tag a never-migrated machine checks out to move its old folders.
pub const LAST_MIGRATE_TAG: &str = "last-migrate";

/// What `klug migrate` and `klug plan migrate` say now.
pub const ENDED: &str = "klug: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.";

/// The same, for one product: what its installer's `--migrate` says too.
pub fn ended_line(who: &str) -> String {
    format!(
        "{who}: moving files from the old folder ended with klugutils tag {LAST_MIGRATE_TAG}. Check out that tag, run ./klug update there, then come back to main."
    )
}

/// The old folders of `name` that still hold its files while its new
/// folder (`<root>/data/<t>`) is not there: real folders only (Ply's
/// `~/.ply -> data/ply` symlink is not one). None for a product that is not
/// one of the seven, or whose files are not stranded.
pub fn unmoved(ctx: &Ctx, name: &str) -> Option<Vec<PathBuf>> {
    let l = layout::layout(ctx, name)?;
    let present = l.present();
    (!present.is_empty() && !l.new_exists()).then_some(present)
}

/// What setup, update and install put in the ending for a product left
/// alone because its files are still in its old folder (the plan already
/// said `left alone:`).
pub fn skip_unmoved(ctx: &Ctx, unmoved: &[(String, Vec<PathBuf>)]) {
    for (n, olds) in unmoved {
        let shown: Vec<String> = olds.iter().map(|p| tilde(p, &ctx.home)).collect();
        let mut run = ctx.run.borrow_mut();
        run.not_run(
            std::slice::from_ref(n),
            &format!("its files are still in {}", shown.join(" + ")),
        );
        run.need(&ended_line(n));
    }
}

/// `klug migrate [...]`: ended; says how, changes nothing, exits 1.
/// `--help` gets the same words and exit 0.
pub fn command(_ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    writeln!(out, "{ENDED}").map_err(w)?;
    let help = rest.iter().any(|a| a == "--help" || a == "-h");
    Ok(if help { 0 } else { 1 })
}

/// `klug plan migrate [...]`: the same.
pub fn plan_command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    command(ctx, out, rest)
}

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
                "both {} and {} exist: `./klug check` says which to keep",
                shown.join(" + "),
                tilde(&layout.new, &ctx.home)
            ))
        } else if !named && !info.selected && (installed.is_some() || !present.is_empty()) {
            State::Skip("not selected here".to_string())
        } else if !present.is_empty() {
            if installed.is_some() || named {
                State::Pending
            } else {
                State::Skip(format!("not installed, but {} is there", shown.join(" + ")))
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
        writeln!(out, "Ply's old-folder symlink (~/.ply):").map_err(w)?;
        ply_link(ctx, out, m, reg)?;
    }
    Ok(())
}
