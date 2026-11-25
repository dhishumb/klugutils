//! `klug update [--fetch] [--dry-run]`: builds and installs, with each
//! installer's `--upgrade`, only the installed products whose
//! `products/<t>` changed since klug installed them (or that differ from
//! their pin), as `install` decides; removes the build folders. It never
//! pulls: where the code is edited it builds what is there, and it says when
//! the checkout is behind its remote-tracking branch (a fetch only with
//! `--fetch`).

use std::io::Write;

use crate::grant;
use crate::install::{execute, installer_env, show_plan};
use crate::live::{self, git};
use crate::manifest::Manifest;
use crate::plan;
use crate::registry::Registry;
use crate::util::Result;
use crate::{Ctx, flags, migrate, privacy};

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// How far HEAD is behind its upstream (else `origin/HEAD`), from the local
/// remote-tracking ref: (ref, commits). None when there is no such ref.
pub fn behind(ctx: &Ctx) -> Option<(String, u64)> {
    for r in ["@{upstream}", "origin/HEAD"] {
        let Ok(name) = git(ctx, &["rev-parse", "--abbrev-ref", r]) else {
            continue;
        };
        if let Ok(n) = git(ctx, &["rev-list", "--count", &format!("HEAD..{r}")]) {
            return n.parse().ok().map(|n| (name, n));
        }
    }
    None
}

pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let (fl, names) = flags(rest, &["--fetch", "--dry-run"])?;
    if !names.is_empty() {
        return Err(
            "usage: klug update [--fetch] [--dry-run] (it looks at every installed product; `klug install <t>` for one)"
                .to_string(),
        );
    }
    let fetch = fl.iter().any(|f| f == "--fetch");
    let dry = fl.iter().any(|f| f == "--dry-run");
    if fetch {
        git(ctx, &["fetch", "--quiet"])?;
    }
    match behind(ctx) {
        Some((r, n)) if n > 0 => writeln!(
            out,
            "note: this checkout is {n} commit{} behind {r}{}; klug update never pulls: `git pull` first to install them",
            if n == 1 { "" } else { "s" },
            if fetch { "" } else { " (as of the last fetch)" }
        )
        .map_err(w)?,
        _ => {}
    }
    let m = Manifest::load(&ctx.repo)?;
    let reg = if dry {
        Registry::open_read(&ctx.klug_home)?
    } else {
        Registry::open(&ctx.klug_home)?
    };
    // Only what is installed and selected here; a product that isn't
    // installed is `klug install`'s.
    let mut installed = Vec::new();
    for n in m.names() {
        let t = m.get(&n)?;
        let info = live::Info::gather(ctx, &reg, &n, t)?;
        if info.selected && info.installed.is_some() {
            installed.push(n);
        }
    }
    if installed.is_empty() {
        writeln!(
            out,
            "klug update: nothing is installed here; `klug install` installs"
        )
        .map_err(w)?;
        return Ok(0);
    }
    let mut p = plan::make(ctx, &m, &reg, &installed)?;
    let fresh: Vec<String> = p
        .steps
        .iter()
        .filter(|s| !s.upgrade)
        .map(|s| s.tenant.clone())
        .collect();
    for n in &fresh {
        p.warnings.push(format!(
            "{n} is needed but not installed; left alone (`klug install {n}` installs it)"
        ));
    }
    p.steps.retain(|s| s.upgrade);
    show_plan(out, &p)?;
    if dry || p.steps.is_empty() {
        if !dry {
            migrate::ply_link_retry(ctx, out, &m, &reg)?;
            privacy::after_run(ctx, out);
        }
        return Ok(0);
    }
    let tenants: Vec<String> = p.steps.iter().map(|s| s.tenant.clone()).collect();
    let grants = grant::begin(ctx, out, &m, &reg, &tenants);
    let mut env = installer_env(ctx, &m, &reg, false)?;
    if let Some(g) = &grants {
        env.extend(g.env());
    }
    let code = execute(ctx, out, &m, &reg, &p, "update", &env, grants.as_ref())?;
    drop(grants);
    migrate::ply_link_retry(ctx, out, &m, &reg)?;
    // An install that ends untrusted is not finished (grant-once.md).
    privacy::after_run(ctx, out);
    Ok(code)
}
