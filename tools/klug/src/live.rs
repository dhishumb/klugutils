//! What is installed right now, and what the mirror holds.

use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

use crate::Ctx;
use crate::manifest::Tenant;
use crate::registry::{Registry, TenantRow};
use crate::util::{Result, capture, expand, parse_version, sha256_file};

/// `--version` and friends get this long.
const VERSION_LIMIT: Duration = Duration::from_secs(20);

/// Runs a version-style command (argv[0] may start with `~/`) and returns
/// the first x.y.z in its output; None when it is missing or fails.
pub fn version_of(ctx: &Ctx, argv: &[String]) -> Option<String> {
    let (prog, args) = argv.split_first()?;
    let prog = expand(prog, &ctx.home);
    if prog.components().count() > 1 && !prog.exists() {
        return None;
    }
    let mut cmd = Command::new(&prog);
    cmd.args(args);
    ctx.child_env(&mut cmd);
    match capture(cmd, VERSION_LIMIT) {
        Ok((true, out)) => parse_version(&out),
        _ => None,
    }
}

/// The tenant's installed version (its `version` command).
pub fn installed_version(ctx: &Ctx, t: &Tenant) -> Option<String> {
    version_of(ctx, &t.version)
}

/// sha256 of each binary that exists, by its manifest path.
pub fn binary_hashes(ctx: &Ctx, t: &Tenant) -> BTreeMap<String, String> {
    t.binaries
        .iter()
        .filter_map(|b| {
            let p = expand(b, &ctx.home);
            sha256_file(&p).ok().map(|h| (b.clone(), h))
        })
        .collect()
}

pub fn git(ctx: &Ctx, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(&ctx.repo).args(args);
    ctx.child_env(&mut cmd);
    let out = cmd.output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The committed tree of `products/<t>` (`git rev-parse HEAD:products/<t>`).
pub fn mirror_tree(ctx: &Ctx, name: &str) -> Result<String> {
    git(ctx, &["rev-parse", &format!("HEAD:products/{name}")])
}

/// The last commit that changed `products/<t>`.
pub fn mirror_commit(ctx: &Ctx, name: &str) -> Result<String> {
    git(
        ctx,
        &[
            "log",
            "-1",
            "--format=%H",
            "--",
            &format!("products/{name}"),
        ],
    )
}

/// Everything klug knows about one tenant right now.
pub struct Info {
    pub name: String,
    pub selected: bool,
    pub allowed: bool,
    pub installed: Option<String>,
    pub hashes: BTreeMap<String, String>,
    pub row: Option<TenantRow>,
    pub tree: String,
}

impl Info {
    pub fn gather(ctx: &Ctx, reg: &Registry, name: &str, t: &Tenant) -> Result<Info> {
        let row = reg.tenant(name)?;
        let allowed = t.allowed_on(&ctx.os);
        let selected = row.as_ref().and_then(|r| r.selected).unwrap_or(allowed) && allowed;
        let installed = installed_version(ctx, t);
        let hashes = if installed.is_some() {
            binary_hashes(ctx, t)
        } else {
            BTreeMap::new()
        };
        Ok(Info {
            name: name.to_string(),
            selected,
            allowed,
            installed,
            hashes,
            row,
            tree: mirror_tree(ctx, name)?,
        })
    }

    /// Whether klug recorded this install: same version and binaries.
    pub fn recorded(&self) -> bool {
        match (&self.row, &self.installed) {
            (Some(r), Some(v)) => {
                r.installed_version.as_deref() == Some(v.as_str()) && r.sha256 == self.hashes
            }
            _ => false,
        }
    }

    /// ok | failed | waiting | outside | never | not here. A failed install
    /// stays `failed`, and one whose installer asked to wait (exit 75)
    /// `waiting`, until an install or an adoption succeeds. `not here`: not
    /// for this platform (klug.toml `platforms`), whatever is installed.
    pub fn state(&self) -> String {
        if !self.allowed {
            "not here"
        } else if self.row.as_ref().is_some_and(|r| r.state == "failed") {
            "failed"
        } else if self.row.as_ref().is_some_and(|r| r.state == "waiting") {
            "waiting"
        } else if self.installed.is_none() {
            "never"
        } else if !self.recorded() {
            "outside"
        } else {
            "ok"
        }
        .to_string()
    }

    /// Whether the mirror's tree moved since klug recorded the install;
    /// None when klug has no tree for it.
    pub fn changed(&self) -> Option<bool> {
        let recorded = self.row.as_ref()?.installed_tree.as_ref()?;
        Some(*recorded != self.tree)
    }
}
