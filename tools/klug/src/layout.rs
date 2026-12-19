//! Where each product's files are, before and after the move to
//! `<root>/data/<t>` (docs/plans/klug-migrate.md). Moving them ended with
//! the `last-migrate` tag; klug still knows the old places, for `klug
//! check`, `setup`/`update`/`install` (which leave a product whose files
//! are still there alone) and snapshot/verify. Every path comes from
//! `shared/klug-paths`, read through [`PathEnv`] so klug's own HOME and
//! KLUG_HOME (a scratch dir in tests) are the ones it sees.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use klug_paths::Product;

use crate::Ctx;
use crate::manifest::Manifest;
use crate::registry::Registry;
use crate::util::expand;

/// The order klug looks at the products' folders in (the order `klug
/// migrate` moved them in, before it ended): simplest first, Pluck last.
/// Earwig came after moving folders ended and has no old folder klug
/// knows ([`layout`] gives it none), so it is last and never moved here.
pub const MIGRATE_ORDER: [&str; 8] = [
    "issei", "kludge", "ermine", "yoink", "tatami", "ply", "pluck", "earwig",
];

/// The products that use `<root>/data/<t>` when their old folder is there
/// too, in their program and in their installer's `--upgrade`, so klug
/// updates them as usual when both are (src/check.rs names the old one):
/// - the programs find their folder through klug-paths' `data_dir`, the
///   new folder once it is one (shared/klug-paths/src/lib.rs `data_dir_in`;
///   ply-config paths.rs, kludge-core paths.rs, issei db/mod.rs, pluck
///   paths.rs, yoink-desktop storage.rs, ermine-rpc `ermine_dir_in`,
///   tatami's `tatami_*_dir`);
/// - the installers: Ply `PLY_HOME_DIR=$NEW_DIR` once it is a folder,
///   Kludge `KLUDGE_DIR`, Ermine and Pluck `DATA_DIR`, the same rule; Issei
///   and Yoink ask the new build (`store where`), Tatami `tatami paths`;
/// - Earwig (products/earwig/crates/earwig-core/src/proxy/mod.rs
///   `data_dir`) always uses `data/earwig`, and moves its own 0.1.0 folder
///   (`~/Library/Application Support/earwig`) there once, on first start.
///
/// (Their `--migrate` has ended: it refuses at once, src/migrate.rs.)
pub const NEW_WINS: [&str; 8] = [
    "ply", "kludge", "issei", "tatami", "ermine", "yoink", "pluck", "earwig",
];

/// klug-paths' view of the environment: klug's HOME and root, and the
/// other variables as klug sees them (`Ctx::var`). The password database's
/// home is never consulted: klug decides no Keychain account.
pub struct PathEnv<'a>(pub &'a Ctx);

impl klug_paths::Env for PathEnv<'_> {
    fn var_os(&self, key: &str) -> Option<OsString> {
        match key {
            "HOME" => Some(self.0.home.clone().into_os_string()),
            klug_paths::ROOT_ENV => Some(self.0.klug_home.clone().into_os_string()),
            _ => self.0.var(key).map(OsString::from),
        }
    }

    fn passwd_home(&self) -> Option<PathBuf> {
        None
    }
}

/// The product a tenant name stands for, if it is one of klug-paths'.
pub fn product(name: &str) -> Option<Product> {
    Product::ALL.into_iter().find(|p| p.name() == name)
}

/// One old folder and where it goes under `data/<t>`.
#[derive(Debug, Clone)]
pub struct Old {
    pub path: PathBuf,
    /// The sub-folder of `data/<t>` it becomes ("" for the folder itself).
    pub sub: &'static str,
    /// Data (backed up, and must be gone once migrated), or only a socket
    /// folder (Tatami's `~/.tatami/run`).
    pub data: bool,
}

/// A product's old and new places.
#[derive(Debug, Clone)]
pub struct Layout {
    pub product: Product,
    pub new: PathBuf,
    pub old: Vec<Old>,
}

impl Layout {
    /// The new path an old one moves to.
    pub fn target(&self, o: &Old) -> PathBuf {
        if o.sub.is_empty() {
            self.new.clone()
        } else {
            self.new.join(o.sub)
        }
    }

    /// The old data folders that are there now: real folders, not a
    /// symlink (Ply's `~/.ply -> data/ply` bridge is not an old folder).
    pub fn present(&self) -> Vec<PathBuf> {
        self.old
            .iter()
            .filter(|o| o.data && is_real_dir(&o.path))
            .map(|o| o.path.clone())
            .collect()
    }

    /// Whether `data/<t>` is a folder.
    pub fn new_exists(&self) -> bool {
        is_real_dir(&self.new)
    }

    /// Moved: the new folder is there and no old data folder is.
    pub fn migrated(&self) -> bool {
        self.new_exists() && self.present().is_empty()
    }

    /// Ply's compatibility symlink: the old path when it is a symlink.
    pub fn old_link(&self) -> Option<PathBuf> {
        self.old
            .iter()
            .find(|o| {
                o.path
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
            })
            .map(|o| o.path.clone())
    }
}

/// A real directory (not followed through a symlink).
pub fn is_real_dir(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// The product's layout on this machine; None for a tenant that is not one
/// of the products, or when there is no home to put it under. Earwig has
/// no old folder here: it moves its own (klug_paths::earwig_legacy_dir), so
/// klug never leaves it alone for one.
pub fn layout(ctx: &Ctx, name: &str) -> Option<Layout> {
    let p = product(name)?;
    let env = PathEnv(ctx);
    let new = klug_paths::new_dir_in(&env, p)?;
    let old = match p {
        Product::Tatami => vec![
            Old {
                path: klug_paths::tatami_legacy_config_dir_in(&env)?,
                sub: "config",
                data: true,
            },
            Old {
                path: klug_paths::tatami_legacy_state_dir_in(&env)?,
                sub: "state",
                data: true,
            },
            Old {
                path: klug_paths::tatami_legacy_run_dir_in(&env)?,
                sub: "run",
                data: false,
            },
        ],
        Product::Earwig => Vec::new(),
        _ => vec![Old {
            path: klug_paths::legacy_dir_in(&env, p)?,
            sub: "",
            data: true,
        }],
    };
    Some(Layout {
        product: p,
        new,
        old,
    })
}

/// The shared recovery recipient: (old, new).
pub fn recovery_pub(ctx: &Ctx) -> (Option<PathBuf>, PathBuf) {
    let env = PathEnv(ctx);
    (
        klug_paths::legacy_recovery_pub_in(&env),
        ctx.klug_home.join(klug_paths::RECOVERY_PUB_FILE),
    )
}

/// Every old path and the new one it moves to, for verify: each product's
/// old folders, and the recovery recipient.
pub fn moves(ctx: &Ctx, m: &Manifest) -> Vec<(PathBuf, PathBuf)> {
    let mut v = Vec::new();
    for n in m.names() {
        if let Some(l) = layout(ctx, &n) {
            for o in &l.old {
                v.push((o.path.clone(), l.target(o)));
            }
        }
    }
    if let (Some(old), new) = recovery_pub(ctx) {
        v.push((old, new));
    }
    v
}

/// A klug.toml path: `$KLUG_HOME/x` (the root), `$APP_DIR/x` (the app
/// folder), `$XDG_RUNTIME_DIR/x` ([`runtime_dir`]), `~/x` (the home), else as
/// given. A `$XDG_RUNTIME_DIR/` path with no runtime folder here (macOS, or
/// none on Linux) is returned as written, a relative path nothing is at:
/// [`path_here`] says None for it.
pub fn path(ctx: &Ctx, s: &str, app_dir: &Path) -> PathBuf {
    path_here(ctx, s, app_dir).unwrap_or_else(|| PathBuf::from(s))
}

/// [`path`], or None for a `$XDG_RUNTIME_DIR/` path on a machine without
/// one (it names nothing here: snapshot leaves it out).
pub fn path_here(ctx: &Ctx, s: &str, app_dir: &Path) -> Option<PathBuf> {
    Some(if let Some(rest) = s.strip_prefix("$KLUG_HOME/") {
        ctx.klug_home.join(rest)
    } else if let Some(rest) = s.strip_prefix("$APP_DIR/") {
        app_dir.join(rest)
    } else if let Some(rest) = s.strip_prefix("$XDG_RUNTIME_DIR/") {
        runtime_dir(ctx)?.join(rest)
    } else {
        expand(s, &ctx.home)
    })
}

/// Linux: the session's runtime folder, where Ply and Kludge keep their
/// sockets (klug_paths::run_dir). `XDG_RUNTIME_DIR` when set; else, for a
/// real run (not KLUG_SCRATCH=1, not a test's isolated context),
/// `/run/user/<uid>` when that is this user's folder: what the user's
/// daemons were started with, even when klug runs from a shell that lost
/// the variable (su, cron, `env -i`). None on macOS, where no product
/// keeps a socket there.
pub fn runtime_dir(ctx: &Ctx) -> Option<PathBuf> {
    if ctx.os != "linux" {
        return None;
    }
    if let Some(d) = ctx.var("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    if ctx.isolated || scratch(ctx) {
        return None;
    }
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let d = PathBuf::from(format!("/run/user/{uid}"));
    use std::os::unix::fs::MetadataExt;
    d.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.uid() == uid)
        .then_some(d)
}

use crate::util::writable;

/// The folder the `.app` bundles go in, and why:
/// 1. `APP_DIR` when set;
/// 2. the one this machine recorded (`klug migrate` / `install` record it);
/// 3. under `KLUG_SCRATCH=1`, `~/Applications` (the scratch home's);
/// 4. else the first of klug.toml's `app_dirs` that is writable, the last
///    one (`~/Applications`) when none is.
pub fn app_dir(ctx: &Ctx, m: &Manifest, reg: &Registry) -> (PathBuf, &'static str) {
    if let Some(d) = ctx.var("APP_DIR").filter(|d| !d.is_empty()) {
        return (expand(&d, &ctx.home), "APP_DIR");
    }
    if let Ok(Some(d)) = reg.machine("app_dir") {
        return (PathBuf::from(d), "recorded");
    }
    if scratch(ctx) {
        return (ctx.home.join("Applications"), "KLUG_SCRATCH=1");
    }
    let dirs = m.app_dirs();
    for d in &dirs {
        let p = expand(d, &ctx.home);
        if p.is_dir() && writable(&p) {
            return (p, "writable");
        }
    }
    let last = dirs.last().map(String::as_str).unwrap_or("~/Applications");
    (expand(last, &ctx.home), "fallback")
}

/// `KLUG_SCRATCH=1`: a scratch install (ad hoc signing, no launchctl, no
/// certificate).
pub fn scratch(ctx: &Ctx) -> bool {
    ctx.var("KLUG_SCRATCH").as_deref() == Some("1")
}
