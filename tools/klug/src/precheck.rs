//! The precheck: what a product's build needs of this machine that can be
//! known before anything is built, looked at in the plan phase of setup,
//! update and install (before any password is asked) and by `klug check`.
//!
//! - **Rust.** A product whose `Cargo.toml` declares `rust-version` (its
//!   `[package]` or `[workspace.package]`, or a member under `crates/`
//!   with its own) needs at least that rustc. The one asked is the one its
//!   installer's `cargo build` would use: `cargo` on the installers' PATH,
//!   and the `rustc` beside it (rustup's proxies sit together in
//!   `~/.cargo/bin`, a distribution's in `/usr/bin`), run in the product's
//!   folder so rustup picks the toolchain it would. No declaration, no
//!   requirement.
//! - **The system.** klug.toml's `needs` (src/manifest.rs `Need`): there
//!   when `pkg-config --exists`, a command on the installers' PATH, or a
//!   file says so; missing, the package for this machine's package
//!   manager (pacman, apt, dnf; `/etc/os-release`).
//!
//! A product that falls short is left out of the run with one line saying
//! what is missing and the command that fixes it; the others install as
//! usual, and the ending repeats it as a `needs you` line. klug never
//! installs anything here.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::Ctx;
use crate::layout;
use crate::manifest::{Manifest, Need, Tenant};
use crate::util::{expand, tilde};

/// How long `rustc --version` or `pkg-config` gets.
const ASK_LIMIT: Duration = Duration::from_secs(10);

/// The test seam for `/etc/os-release`: honoured only in an isolated
/// context (klug's tests) or a scratch run.
pub const OS_RELEASE_ENV: &str = "KLUG_OS_RELEASE";

/// One thing a product's build or run needs and this machine lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Short {
    pub tenant: String,
    /// What is missing, plainly, the product named.
    pub what: String,
    /// The exact command (or step) that puts it right.
    pub fix: String,
}

impl Short {
    /// The ending's `needs you` line (the closing check's shape, so the
    /// two never say it twice).
    pub fn need(&self) -> String {
        format!("{}; fix: {}", self.what, self.fix)
    }
}

/// What `names` lack on this machine, each product in turn.
pub fn check(ctx: &Ctx, m: &Manifest, names: &[String]) -> Vec<Short> {
    let mut v = Vec::new();
    for n in names {
        if let Ok(t) = m.get(n) {
            v.extend(product(ctx, n, t));
        }
    }
    v
}

/// What one product lacks: its Rust, then its system needs.
pub fn product(ctx: &Ctx, name: &str, t: &Tenant) -> Vec<Short> {
    let dir = ctx.repo.join("products").join(name);
    let mut v = Vec::new();
    if let Some(s) = rust(ctx, name, &dir) {
        v.push(s);
    }
    let missing: Vec<&Need> = t
        .needs
        .iter()
        .filter(|n| n.os == ctx.os && !present(ctx, n))
        .collect();
    if !missing.is_empty() {
        let what: Vec<&str> = missing.iter().map(|n| n.what.as_str()).collect();
        v.push(Short {
            tenant: name.to_string(),
            what: format!("{name}: missing on this machine: {}", what.join(", ")),
            fix: install_line(ctx, &missing),
        });
    }
    v
}

/// The PATH the installers get: klug's (with this run's overrides).
fn child_path(ctx: &Ctx) -> Option<String> {
    ctx.var("PATH").or_else(|| std::env::var("PATH").ok())
}

/// `prog` on the installers' PATH.
fn on_path(ctx: &Ctx, prog: &str) -> Option<PathBuf> {
    let path = child_path(ctx)?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(prog))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `prog args` in `dir` with the installers' environment, stdin closed,
/// killed after [`ASK_LIMIT`]: (exit success, stdout).
fn ask(ctx: &Ctx, prog: &Path, args: &[&str], dir: &Path) -> Option<(bool, String)> {
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ctx.child_env(&mut cmd);
    // A rustup proxy never fetches a toolchain because klug looked.
    cmd.env("RUSTUP_AUTO_INSTALL", "0");
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < ASK_LIMIT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    Some((status.success(), reader.join().unwrap_or_default()))
}

// ---------------------------------------------------------------- Rust

/// A version as numbers: `1.100` is (1, 100, 0).
fn version(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.trim().split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next().unwrap_or("0").parse().ok()?;
    let patch = it
        .next()
        .unwrap_or("0")
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("0")
        .parse()
        .unwrap_or(0);
    Some((major, minor, patch))
}

/// The `rust-version` a Cargo.toml declares for itself (`[package]`, or
/// `[workspace.package]` at a workspace's root).
fn declared(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: toml::Table = toml::from_str(&text).ok()?;
    let get = |t: Option<&toml::Value>| {
        t.and_then(|p| p.get("rust-version"))
            .and_then(|r| r.as_str())
            .map(str::to_string)
    };
    get(v.get("package")).or_else(|| get(v.get("workspace").and_then(|w| w.get("package"))))
}

/// The highest `rust-version` the product's workspace declares: its root
/// Cargo.toml and the members under `crates/` that name their own.
pub fn required(dir: &Path) -> Option<String> {
    let mut found: Vec<String> = declared(&dir.join("Cargo.toml")).into_iter().collect();
    if let Ok(rd) = std::fs::read_dir(dir.join("crates")) {
        for e in rd.flatten() {
            found.extend(declared(&e.path().join("Cargo.toml")));
        }
    }
    found
        .into_iter()
        .filter(|r| version(r).is_some())
        .max_by_key(|r| version(r))
}

/// The rustc the product's `cargo build` would use, and its version.
fn toolchain(ctx: &Ctx, dir: &Path) -> Option<(PathBuf, String)> {
    let cargo = on_path(ctx, "cargo")?;
    let beside = cargo.parent().map(|d| d.join("rustc"));
    let rustc = beside
        .filter(|p| is_executable(p))
        .or_else(|| on_path(ctx, "rustc"))?;
    let (ok, text) = ask(ctx, &rustc, &["--version"], dir)?;
    if !ok {
        return None;
    }
    // `rustc 1.99.1 (abc 2026-11-26)`.
    let v = text.split_whitespace().nth(1)?.to_string();
    Some((rustc, v))
}

/// Whether `rustc` is rustup's proxy (its `rustup` beside it).
fn from_rustup(rustc: &Path) -> bool {
    rustc
        .parent()
        .is_some_and(|d| is_executable(&d.join("rustup")))
}

fn rust(ctx: &Ctx, name: &str, dir: &Path) -> Option<Short> {
    let need = required(dir)?;
    let Some((rustc, have)) = toolchain(ctx, dir) else {
        return Some(Short {
            tenant: name.to_string(),
            what: format!(
                "{name}: no Rust on the PATH its build uses (it needs rustc {need} or newer)"
            ),
            fix: "install rustup (https://rustup.rs), then `rustup default stable`".to_string(),
        });
    };
    if version(&have)? >= version(&need)? {
        return None;
    }
    let shown = tilde(&rustc, &ctx.home);
    let fix = if from_rustup(&rustc) {
        "rustup update stable".to_string()
    } else {
        let update = match family(ctx) {
            Some(Family::Pacman) => "sudo pacman -Syu rust",
            Some(Family::Apt) => "sudo apt update && sudo apt upgrade rustc cargo",
            Some(Family::Dnf) => "sudo dnf upgrade rust cargo",
            None if ctx.os == "macos" => "brew upgrade rust",
            None => "the system's package manager",
        };
        format!(
            "{shown} is the system's, not rustup's: `{update}` if that brings {need}, else install rustup (https://rustup.rs) and put ~/.cargo/bin first on PATH"
        )
    };
    Some(Short {
        tenant: name.to_string(),
        what: format!(
            "{name}: needs rustc {need} or newer; the build here would use {shown} {have}"
        ),
        fix,
    })
}

// ---------------------------------------------------------------- the system

fn present(ctx: &Ctx, n: &Need) -> bool {
    if n.files.iter().any(|f| expand(f, &ctx.home).exists()) {
        return true;
    }
    if n.commands.iter().any(|c| on_path(ctx, c).is_some()) {
        return true;
    }
    if let Some(pc) = &n.pkg_config
        && let Some(prog) = on_path(ctx, "pkg-config")
        && let Some((true, _)) = ask(ctx, &prog, &["--exists", pc], &ctx.repo)
    {
        return true;
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Pacman,
    Apt,
    Dnf,
}

/// This machine's package manager, from `/etc/os-release` (`ID`,
/// `ID_LIKE`).
fn family(ctx: &Ctx) -> Option<Family> {
    if ctx.os != "linux" {
        return None;
    }
    let path = match ctx.var(OS_RELEASE_ENV) {
        Some(p) if ctx.isolated || layout::scratch(ctx) => PathBuf::from(p),
        _ => PathBuf::from("/etc/os-release"),
    };
    let text = std::fs::read_to_string(path).ok()?;
    let mut ids = Vec::new();
    for l in text.lines() {
        if let Some(v) = l.strip_prefix("ID=").or_else(|| l.strip_prefix("ID_LIKE=")) {
            ids.extend(v.trim_matches('"').split_whitespace().map(str::to_string));
        }
    }
    ids.iter().find_map(|id| match id.as_str() {
        "arch" | "manjaro" | "endeavouros" => Some(Family::Pacman),
        "debian" | "ubuntu" => Some(Family::Apt),
        "fedora" | "rhel" | "centos" => Some(Family::Dnf),
        _ => None,
    })
}

/// The one command that installs every missing need, for this machine's
/// package manager; each family's package names when it can't be told.
fn install_line(ctx: &Ctx, missing: &[&Need]) -> String {
    let pkgs = |f: fn(&Need) -> Option<&String>| -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for n in missing {
            if let Some(p) = f(n)
                && !v.contains(p)
            {
                v.push(p.clone());
            }
        }
        v
    };
    let pacman = pkgs(|n| n.pacman.as_ref());
    let apt = pkgs(|n| n.apt.as_ref());
    let dnf = pkgs(|n| n.dnf.as_ref());
    match family(ctx) {
        Some(Family::Pacman) if !pacman.is_empty() => {
            format!("sudo pacman -S --needed {}", pacman.join(" "))
        }
        Some(Family::Apt) if !apt.is_empty() => format!("sudo apt install {}", apt.join(" ")),
        Some(Family::Dnf) if !dnf.is_empty() => format!("sudo dnf install {}", dnf.join(" ")),
        _ => {
            let mut v = Vec::new();
            if !pacman.is_empty() {
                v.push(format!(
                    "Arch: sudo pacman -S --needed {}",
                    pacman.join(" ")
                ));
            }
            if !apt.is_empty() {
                v.push(format!(
                    "Debian, Ubuntu: sudo apt install {}",
                    apt.join(" ")
                ));
            }
            if !dnf.is_empty() {
                v.push(format!("Fedora: sudo dnf install {}", dnf.join(" ")));
            }
            if v.is_empty() {
                "install it with the system's package manager".to_string()
            } else {
                v.join("; ")
            }
        }
    }
}

// ---------------------------------------------------------------- the run

/// Says the precheck's findings for a run (the plan phase), and puts each
/// in the ending: the product left out of the run, the fix a `needs you`.
pub fn say(ctx: &Ctx, out: &mut dyn std::io::Write, shorts: &[Short]) -> crate::util::Result<()> {
    if shorts.is_empty() {
        return Ok(());
    }
    let w = |e: std::io::Error| e.to_string();
    let mut names: Vec<String> = Vec::new();
    for s in shorts {
        if !names.contains(&s.tenant) {
            names.push(s.tenant.clone());
        }
    }
    writeln!(
        out,
        "  ⚠ precheck: {} left out of this run, before anything is built; the others go on:",
        names.join(" ")
    )
    .map_err(w)?;
    for s in shorts {
        writeln!(out, "    {}", s.what).map_err(w)?;
        writeln!(out, "      fix: {}", s.fix).map_err(w)?;
    }
    let mut run = ctx.run.borrow_mut();
    run.not_run(
        &names,
        "the precheck: something its build needs is missing (below)",
    );
    for s in shorts {
        run.need(&s.need());
    }
    run.next(crate::summary::NEXT_PRECHECK, &shorts[0].fix);
    Ok(())
}

/// Leaves out of `plan`'s steps every product the precheck finds short,
/// and every one that requires such a product among them; they go in
/// `plan.blocked`.
pub fn hold_back(ctx: &Ctx, m: &Manifest, plan: &mut crate::plan::Plan) {
    let planned: Vec<String> = plan.steps.iter().map(|s| s.tenant.clone()).collect();
    let mut shorts = check(ctx, m, &planned);
    if shorts.is_empty() {
        return;
    }
    let held = held(m, &shorts, &planned);
    for h in &held {
        if shorts.iter().any(|s| &s.tenant == h) {
            continue;
        }
        let deps: Vec<String> = m
            .get(h)
            .map(|t| {
                t.requires
                    .keys()
                    .filter(|d| held.contains(d))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        shorts.push(Short {
            tenant: h.clone(),
            what: format!(
                "{h}: requires {}, which this run leaves out",
                deps.join(", ")
            ),
            fix: format!(
                "the fix for {} above, then `./klug update`",
                deps.join(", ")
            ),
        });
    }
    plan.steps.retain(|s| !held.contains(&s.tenant));
    plan.blocked = shorts;
}

/// The products in `shorts`, and every product whose `requires` names
/// one of them among `planned` (it would install against a build this run
/// does not make).
pub fn held(m: &Manifest, shorts: &[Short], planned: &[String]) -> Vec<String> {
    let mut held: Vec<String> = Vec::new();
    for s in shorts {
        if !held.contains(&s.tenant) {
            held.push(s.tenant.clone());
        }
    }
    loop {
        let more: Vec<String> = planned
            .iter()
            .filter(|n| !held.contains(n))
            .filter(|n| {
                m.get(n).is_ok_and(|t| {
                    t.requires
                        .keys()
                        .any(|d| held.contains(d) && planned.contains(d))
                })
            })
            .cloned()
            .collect();
        if more.is_empty() {
            return held;
        }
        held.extend(more);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(version("1.99.1") < version("1.100"));
        assert_eq!(version("1.100"), Some((1, 100, 0)));
        assert_eq!(version("1.91.0-nightly"), Some((1, 91, 0)));
        assert!(version("1.100.0") >= version("1.100"));
    }

    #[test]
    fn the_highest_declared_rust_version_wins() {
        let dir = std::env::temp_dir().join(format!("klug-precheck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("crates/a")).unwrap();
        std::fs::create_dir_all(dir.join("crates/b")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n[workspace.package]\nrust-version = \"1.91\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("crates/a/Cargo.toml"),
            "[package]\nname = \"a\"\nrust-version.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("crates/b/Cargo.toml"),
            "[package]\nname = \"b\"\nrust-version = \"1.100\"\n",
        )
        .unwrap();
        assert_eq!(required(&dir).as_deref(), Some("1.100"));
        std::fs::write(dir.join("crates/b/Cargo.toml"), "[package]\nname = \"b\"\n").unwrap();
        assert_eq!(required(&dir).as_deref(), Some("1.91"));
        std::fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
        assert_eq!(required(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
