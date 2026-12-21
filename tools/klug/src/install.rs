//! `klug install`: runs the plan through each tenant's own installer.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::Ctx;
use crate::grant::{self, Grants};
use crate::layout;
use crate::live::{self, Info};
use crate::manifest::{Manifest, Tenant};
use crate::plan::{self, Plan};
use crate::plyrestart;
use crate::registry::{Registry, Step, TenantRow};
use crate::summary::Outcome;
use crate::util::{Result, expand, hostname, now_secs, private_dir, tilde};

/// The environment every installer klug runs gets, besides `KLUG=1`:
/// - macOS: `SIGN_IDENTITY`, the one certificate, when it exists
///   (`always_sign` for migrate: its preflight made sure it does, or
///   KLUG_SCRATCH=1 makes the installers sign ad hoc anyway), and
///   `APP_DIR`, the app folder ([`layout::app_dir`]), recorded on the way;
/// - Linux: [`session_env`] (no code signing, no .app).
///
/// `KLUG_HOME` is never added: a child inherits it when klug was given one
/// (a scratch run). Setting it for a real run would make every product
/// treat its real folder as a scratch one (klug_paths::is_real_dir is false
/// whenever KLUG_HOME is set) and look for a hashed Keychain account
/// instead of `db-key`.
pub fn installer_env(
    ctx: &Ctx,
    m: &Manifest,
    reg: &Registry,
    always_sign: bool,
) -> Result<Vec<(String, String)>> {
    if ctx.os == "linux" {
        return Ok(session_env(ctx));
    }
    let mut env = Vec::new();
    let identity = m.identity();
    let sign = always_sign
        || (ctx.os == "macos"
            && !layout::scratch(ctx)
            && ctx
                .probe
                .identities()
                .is_ok_and(|ids| ids.iter().any(|(n, valid)| *n == identity && *valid)));
    if sign {
        env.push(("SIGN_IDENTITY".to_string(), identity));
    }
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    reg.set_machine("app_dir", &app_dir.display().to_string())?;
    env.push(("APP_DIR".to_string(), app_dir.display().to_string()));
    Ok(env)
}

/// Linux: the user session the products' daemons run in, set explicitly
/// for every installer (and for `ply daemon shells`), so an installer finds
/// the running plyd's socket and swap-status (`$XDG_RUNTIME_DIR/ply`), the
/// Secret Service on the session bus, and a display for the keyring's
/// unlock prompt, whatever shell klug was started from:
/// - `XDG_RUNTIME_DIR`: [`layout::runtime_dir`];
/// - `DBUS_SESSION_BUS_ADDRESS`: klug's, else `unix:path=<runtime>/bus`
///   when that socket is there;
/// - `DISPLAY`: klug's, when set (none is made up).
///
/// Empty on macOS.
pub fn session_env(ctx: &Ctx) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if ctx.os != "linux" {
        return env;
    }
    let runtime = layout::runtime_dir(ctx);
    if let Some(r) = &runtime {
        env.push(("XDG_RUNTIME_DIR".to_string(), r.display().to_string()));
    }
    let bus = ctx
        .var("DBUS_SESSION_BUS_ADDRESS")
        .filter(|b| !b.is_empty())
        .or_else(|| {
            use std::os::unix::fs::FileTypeExt;
            let sock = runtime.as_ref()?.join("bus");
            sock.symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket())
                .then(|| format!("unix:path={}", sock.display()))
        });
    if let Some(b) = bus {
        env.push(("DBUS_SESSION_BUS_ADDRESS".to_string(), b));
    }
    if let Some(d) = ctx.var("DISPLAY").filter(|d| !d.is_empty()) {
        env.push(("DISPLAY".to_string(), d));
    }
    env
}

/// The exit code with which an installer says it changed nothing and asks
/// to be run again later (EX_TEMPFAIL): Ply on Linux while a plyd that
/// can't switch builds in place holds shells. klug reports the product as
/// waiting, goes on with the others, and tries it again on the next run.
pub const WAITING: i32 = 75;

/// How an installer run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok,
    /// Exit [`WAITING`].
    Waiting,
    Failed,
}

/// Creates `data/<t>` for a product about to be installed for the first
/// time, so it starts in the new layout; nothing when it already has a
/// folder, old or new. Returns the folder it made.
pub fn prepare_new_layout(ctx: &Ctx, name: &str) -> Result<Option<PathBuf>> {
    let Some(l) = layout::layout(ctx, name) else {
        return Ok(None);
    };
    if l.new_exists() || !l.present().is_empty() || l.old_link().is_some() {
        return Ok(None);
    }
    private_dir(&l.new)?;
    Ok(Some(l.new))
}

/// The argv for a step, with a relative script resolved in the tenant's dir.
fn argv(dir: &Path, cmd: &[String]) -> (PathBuf, Vec<String>) {
    let prog = &cmd[0];
    let p = Path::new(prog);
    let prog = if p.is_relative() && p.components().count() > 1 {
        dir.join(p)
    } else {
        PathBuf::from(prog)
    };
    (prog, cmd[1..].to_vec())
}

fn print_plan(out: &mut dyn Write, plan: &Plan) -> Result<()> {
    let w = |e: std::io::Error| e.to_string();
    for (i, s) in plan.steps.iter().enumerate() {
        writeln!(
            out,
            "  {}. {:<7} {} -> {}  ({})",
            i + 1,
            s.tenant,
            s.from.as_deref().unwrap_or("none"),
            s.to,
            s.reasons.join("; ")
        )
        .map_err(w)?;
    }
    Ok(())
}

pub fn show_plan(out: &mut dyn Write, plan: &Plan) -> Result<()> {
    let w = |e: std::io::Error| e.to_string();
    if plan.steps.is_empty() {
        writeln!(out, "klug plan: nothing to install").map_err(w)?;
    } else {
        writeln!(
            out,
            "klug plan: {} to install, in this order:",
            plan.steps.len()
        )
        .map_err(w)?;
        print_plan(out, plan)?;
    }
    for (n, note) in &plan.current {
        if note == "current" {
            continue;
        }
        writeln!(out, "  note: {n}: {note}").map_err(w)?;
    }
    let current: Vec<&str> = plan
        .current
        .iter()
        .filter(|(_, note)| note == "current")
        .map(|(n, _)| n.as_str())
        .collect();
    if !current.is_empty() {
        writeln!(out, "  current: {}", current.join(" ")).map_err(w)?;
    }
    for warning in &plan.warnings {
        writeln!(out, "  warning: {warning}").map_err(w)?;
    }
    for note in &plan.notes {
        writeln!(out, "  note: {note}").map_err(w)?;
    }
    for (n, _) in &plan.unmoved {
        writeln!(out, "  left alone: {}", crate::migrate::ended_line(n)).map_err(w)?;
    }
    Ok(())
}

/// Where a child's output is echoed (our stdout or stderr).
type Echo = Box<dyn Write + Send>;

/// Copies a child's stream to the log and, when echoing, to ours.
fn tee(
    mut from: impl Read + Send + 'static,
    log: Arc<Mutex<File>>,
    echo: Option<Echo>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut echo = echo;
        let mut buf = [0u8; 8192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            if let Ok(mut f) = log.lock() {
                let _ = f.write_all(&buf[..n]);
            }
            if let Some(e) = echo.as_mut() {
                let _ = e.write_all(&buf[..n]);
                let _ = e.flush();
            }
        }
    })
}

/// Runs a tenant's installer (or build) in `dir`, its output tee'd to
/// `log`, with `extra` set over klug's environment. Returns whether it
/// exited 0.
pub fn run_installer(
    ctx: &Ctx,
    dir: &Path,
    cmd: &[String],
    log: &Path,
    extra: &[(String, String)],
) -> Result<bool> {
    run_installer_exit(ctx, dir, cmd, log, extra).map(|e| e == Exit::Ok)
}

/// [`run_installer`], telling a [`WAITING`] exit from a failure.
pub fn run_installer_exit(
    ctx: &Ctx,
    dir: &Path,
    cmd: &[String],
    log: &Path,
    extra: &[(String, String)],
) -> Result<Exit> {
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(log)
            .map_err(|e| format!("open {}: {e}", log.display()))?
    };
    let log = Arc::new(Mutex::new(file));
    let (prog, args) = argv(dir, cmd);
    let mut c = Command::new(&prog);
    c.args(&args)
        .current_dir(dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // The installers read target/release/<bin> from their own checkout
        // (and Ermine's xtask reads <root>/target), so a CARGO_TARGET_DIR
        // elsewhere would leave them without a binary.
        .env_remove("CARGO_TARGET_DIR")
        .env("KLUG", "1");
    ctx.child_env(&mut c);
    for (k, v) in extra {
        c.env(k, v);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("run {}: {e}", prog.display()))?;
    let (o, e): (Option<Echo>, Option<Echo>) = if ctx.echo {
        (
            Some(Box::new(std::io::stdout())),
            Some(Box::new(std::io::stderr())),
        )
    } else {
        (None, None)
    };
    let t1 = tee(child.stdout.take().expect("piped"), log.clone(), o);
    let t2 = tee(child.stderr.take().expect("piped"), log, e);
    let status = child.wait().map_err(|e| e.to_string())?;
    let _ = t1.join();
    let _ = t2.join();
    Ok(match status.code() {
        Some(0) => Exit::Ok,
        Some(WAITING) => Exit::Waiting,
        _ => Exit::Failed,
    })
}

/// After a failed install: its build stays for a retry (the next
/// successful install removes it). Says which folders.
pub fn kept(out: &mut dyn Write, name: &str, t: &Tenant, dir: &Path) {
    let dirs: Vec<String> = t
        .build_dirs()
        .into_iter()
        .filter(|d| dir.join(d).symlink_metadata().is_ok())
        .map(|d| format!("products/{name}/{d}"))
        .collect();
    if !dirs.is_empty() {
        let _ = writeln!(
            out,
            "  kept {} for a retry (the next successful install removes it)",
            dirs.join(" ")
        );
    }
}

/// Removes what the build left in the tenant's dir, unless KEEP_BUILD=1.
pub fn clean(ctx: &Ctx, out: &mut dyn Write, name: &str, t: &Tenant, dir: &Path) {
    if ctx.var("KEEP_BUILD").as_deref() == Some("1") {
        let _ = writeln!(out, "  KEEP_BUILD=1: keeping the build in products/{name}");
        return;
    }
    for d in t.build_dirs() {
        let p = dir.join(&d);
        if p.symlink_metadata().is_ok() {
            match std::fs::remove_dir_all(&p) {
                Ok(()) => {
                    let _ = writeln!(out, "  removed products/{name}/{d}");
                }
                Err(e) => {
                    let _ = writeln!(out, "  could not remove products/{name}/{d}: {e}");
                }
            }
        }
    }
}

pub fn record_ok(ctx: &Ctx, reg: &Registry, name: &str, t: &Tenant, version: &str) -> Result<()> {
    let first = t.binaries.first().map(|b| expand(b, &ctx.home));
    reg.record(&TenantRow {
        name: name.to_string(),
        selected: None,
        state: "ok".to_string(),
        installed_version: Some(version.to_string()),
        installed_tree: Some(live::mirror_tree(ctx, name)?),
        installed_commit: live::mirror_commit(ctx, name).ok(),
        binaries: t.binaries.clone(),
        sha256: live::binary_hashes(ctx, t),
        identity: first.and_then(|p| ctx.probe.signature(&p)),
        installed_at: Some(now_secs()),
    })
}

/// Whether nothing klug knows of is installed here: no tenant answers its
/// version command and the registry has no install.
fn nothing_installed(ctx: &Ctx, m: &Manifest, reg: &Registry) -> Result<bool> {
    for n in m.names() {
        let t = m.get(&n)?;
        if live::installed_version(ctx, t).is_some() {
            return Ok(false);
        }
        if reg
            .tenant(&n)?
            .is_some_and(|r| r.installed_version.is_some())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// On a machine with nothing installed: which products, defaulting to the
/// ones for this platform. None when there is no answer.
fn choose(ctx: &Ctx, out: &mut dyn Write, m: &Manifest) -> Result<Option<Vec<String>>> {
    let w = |e: std::io::Error| e.to_string();
    let defaults: Vec<String> = m
        .names()
        .into_iter()
        .filter(|n| m.tenant[n].selected_by_default(&ctx.os))
        .collect();
    // For this platform, but only when named (klug.toml default_selected).
    let named_only: Vec<String> = m
        .names()
        .into_iter()
        .filter(|n| m.tenant[n].allowed_on(&ctx.os) && !m.tenant[n].default_selected)
        .collect();
    writeln!(
        out,
        "Nothing from klugutils is installed here. For {}: {}",
        ctx.os,
        defaults.join(" ")
    )
    .map_err(w)?;
    if !named_only.is_empty() {
        writeln!(out, "  also, only when named: {}", named_only.join(" ")).map_err(w)?;
    }
    loop {
        let Some(a) = ctx.ask(
            out,
            "Install which? Enter for all of these, or type names (e.g. `ply pluck`): ",
        ) else {
            return Ok(None);
        };
        if a.is_empty() {
            return Ok(Some(defaults));
        }
        let picked: Vec<String> = a
            .split([' ', ','])
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let bad: Vec<&String> = picked
            .iter()
            .filter(|n| !m.tenant.get(*n).is_some_and(|t| t.allowed_on(&ctx.os)))
            .collect();
        if bad.is_empty() {
            return Ok(Some(picked));
        }
        writeln!(
            out,
            "  not a product for {}: {}",
            ctx.os,
            bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")
        )
        .map_err(w)?;
    }
}

pub fn install(
    ctx: &Ctx,
    out: &mut dyn Write,
    only: &[String],
    dry_run: bool,
    auto: &crate::admin::Auto,
) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let m = Manifest::load(&ctx.repo)?;
    if dry_run {
        let reg = Registry::open_read(&ctx.klug_home)?;
        let mut plan = plan::make(ctx, &m, &reg, only)?;
        crate::precheck::hold_back(ctx, &m, &mut plan);
        show_plan(out, &plan)?;
        for b in &plan.blocked {
            writeln!(out, "  precheck: {}; fix: {}", b.what, b.fix).map_err(w)?;
        }
        if !plan.steps.is_empty() {
            writeln!(out, "would run:").map_err(w)?;
        }
        for s in &plan.steps {
            let t = m.get(&s.tenant)?;
            if !s.upgrade
                && let Some(l) = layout::layout(ctx, &s.tenant)
                && !l.new_exists()
                && l.present().is_empty()
            {
                writeln!(
                    out,
                    "  first: create {} (a new install starts in the new layout)",
                    tilde(&l.new, &ctx.home)
                )
                .map_err(w)?;
            }
            let cmd = t.command(s.upgrade);
            writeln!(
                out,
                "  (cd products/{} && KLUG=1 {})  # log: logs/<run>/{}.log",
                s.tenant,
                cmd.join(" "),
                s.tenant
            )
            .map_err(w)?;
            writeln!(out, "  then check: {}", t.version.join(" ")).map_err(w)?;
            if ctx.var("KEEP_BUILD").as_deref() != Some("1") {
                let dirs: Vec<String> = t
                    .build_dirs()
                    .iter()
                    .map(|d| format!("products/{}/{d}", s.tenant))
                    .collect();
                writeln!(out, "  then remove: {}", dirs.join(" ")).map_err(w)?;
            }
        }
        return Ok(0);
    }

    ctx.run.borrow_mut().started = true;
    let reg = Registry::open(&ctx.klug_home)?;
    let mut only = only.to_vec();
    if only.is_empty() && nothing_installed(ctx, &m, &reg)? {
        let Some(chosen) = choose(ctx, out, &m)? else {
            writeln!(out, "klug install: no answer; nothing installed").map_err(w)?;
            return Ok(1);
        };
        for n in m.names() {
            reg.set_selected(&n, chosen.contains(&n))?;
        }
        writeln!(out, "selected: {}", chosen.join(" ")).map_err(w)?;
        // A new machine starts on the one certificate.
        if ctx.os == "macos" && !layout::scratch(ctx) {
            crate::identity::ensure(ctx, out, &m)?;
        }
        only = chosen;
    }
    let mut plan = plan::make(ctx, &m, &reg, &only)?;
    // What a build needs and this machine lacks: left out before anything
    // is asked or built (src/precheck.rs); the others go on.
    crate::precheck::hold_back(ctx, &m, &mut plan);
    show_plan(out, &plan)?;
    crate::precheck::say(ctx, out, &plan.blocked)?;
    crate::migrate::skip_unmoved(ctx, &plan.unmoved);
    ctx.run.borrow_mut().current(
        &plan
            .current
            .iter()
            .filter(|(_, note)| note == "current")
            .map(|(n, _)| n.clone())
            .collect::<Vec<_>>(),
    );
    if plan.steps.is_empty() {
        return Ok(0);
    }
    let mut command = "install".to_string();
    for n in &only {
        command.push(' ');
        command.push_str(n);
    }
    let tenants: Vec<String> = plan.steps.iter().map(|s| s.tenant.clone()).collect();
    // Linux: no installer that needs the login keyring runs without it.
    if let Some(why) = crate::keyring::blocked(ctx, &tenants) {
        writeln!(out, "{}", crate::keyring::refusal("install", &why)).map_err(w)?;
        let mut sum = ctx.run.borrow_mut();
        sum.not_run(&tenants, "the login keyring isn't unlocked");
        sum.next(crate::summary::NEXT_KEYRING, "./klug keyring");
        return Ok(1);
    }
    // Earwig's administrator password, when its step after the install
    // will need one: asked before anything is built, with the keychain
    // password when there is one (one prompt), and held until this
    // returns. Earwig then goes first and its step runs right after it.
    let mut auto = auto.clone();
    let mut at = crate::admin::AtStart::decide(ctx, out, &m, &reg, &tenants, &tenants, &auto)?;
    let asked = grant::wanted(ctx, &m, &tenants);
    let grants = grant::begin_sharing(ctx, out, &m, &reg, &tenants, &mut at)?;
    auto.start = at.start();
    crate::admin::earwig_first(out, &m, &mut plan, &auto)?;
    let mut env = installer_env(ctx, &m, &reg, false)?;
    if let Some(g) = &grants {
        env.extend(g.env());
    }
    let code = execute(
        ctx,
        out,
        &m,
        &reg,
        &plan,
        &command,
        &env,
        grants.as_ref(),
        &mut |out: &mut dyn Write, t: &str| {
            if t == crate::admin::TENANT {
                crate::admin::after_earwig_install(ctx, out, &m, &reg, &tenants, &mut auto)?;
            }
            Ok(())
        },
    );
    let auto = &auto;
    // The products this run installed: a program their installers didn't
    // send, or a run with no terminal (the ending names `klug grant --fix`).
    grant::settle(ctx, out, &m, &reg, &tenants, grants.as_ref(), !asked);
    drop(grants);
    // An install that ends untrusted is not finished (grant-once.md).
    crate::privacy::after_run(ctx, out);
    // Earwig installed here: its shell integration and packet capture.
    if matches!(code, Ok(0)) {
        crate::admin::after_install(ctx, out, &m, &reg, &tenants, auto)?;
    }
    code
}

/// Runs `plan`'s steps through each tenant's installer (`install` or
/// `upgrade`), recording a run called `command`. The first failure stops it.
/// With `grants`, each installer's `klug grant` calls are answered for its
/// own product only. `after_ok` runs after each product installed well,
/// with its name (Earwig's administrator step and shell integration,
/// [`crate::admin::after_earwig_install`]).
#[allow(clippy::too_many_arguments)]
pub fn execute(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    plan: &Plan,
    command: &str,
    env: &[(String, String)],
    grants: Option<&Grants>,
    after_ok: &mut dyn FnMut(&mut dyn Write, &str) -> Result<()>,
) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let verb = command.split_whitespace().next().unwrap_or("install");
    let run = reg.start_run(&hostname(), command)?;
    let logs = ctx.klug_home.join("logs").join(run.to_string());
    private_dir(&logs)?;
    writeln!(out, "run {run}: logs in {}", tilde(&logs, &ctx.home)).map_err(w)?;

    let total = plan.steps.len();
    let mut waiting: Vec<String> = Vec::new();
    for (i, s) in plan.steps.iter().enumerate() {
        let t = m.get(&s.tenant)?;
        let dir = ctx.repo.join("products").join(&s.tenant);
        let log = logs.join(format!("{}.log", s.tenant));
        let info: &Info = &plan.info[&s.tenant];
        writeln!(
            out,
            "==> [{}/{total}] {} {} -> {} ({})",
            i + 1,
            s.tenant,
            s.from.as_deref().unwrap_or("none"),
            s.to,
            s.reasons.join("; ")
        )
        .map_err(w)?;
        // Linux: asked again right before each installer that needs the
        // login keyring (it can go between products).
        if let Some(why) = crate::keyring::blocked(ctx, std::slice::from_ref(&s.tenant)) {
            reg.finish_run(run, "failed")?;
            writeln!(out, "klug: stopped before {}'s installer: {why}", s.tenant).map_err(w)?;
            let rest: Vec<&str> = plan.steps[i..].iter().map(|s| s.tenant.as_str()).collect();
            writeln!(out, "  not run: {}", rest.join(" ")).map_err(w)?;
            {
                let mut sum = ctx.run.borrow_mut();
                let rest: Vec<String> = rest.iter().map(|s| s.to_string()).collect();
                sum.not_run(&rest, "the login keyring isn't unlocked");
                sum.next(crate::summary::NEXT_KEYRING, "./klug keyring");
            }
            writeln!(
                out,
                "  `./klug keyring` makes or unlocks it; then `klug {verb}` again carries on from {}",
                s.tenant
            )
            .map_err(w)?;
            return Ok(1);
        }
        if !s.upgrade
            && let Some(made) = prepare_new_layout(ctx, &s.tenant)?
        {
            writeln!(
                out,
                "  created {} (the new layout)",
                tilde(&made, &ctx.home)
            )
            .map_err(w)?;
        }
        out.flush().map_err(w)?;
        if let Some(g) = grants {
            g.enter(ctx, &s.tenant, t);
        }
        let started = Instant::now();
        let from = plyrestart::mark(&log);
        let mut ran = run_installer_exit(ctx, &dir, t.command(s.upgrade), &log, env);
        if let Some(g) = grants {
            g.leave(ctx, out);
        }
        // Ply waiting for a daemon that can't switch in place (Linux):
        // klug offers the restart; on a yes its install is the new build.
        let mut restart_failed = None;
        if let Some(r) = plyrestart::refusal(&s.tenant, &ran, &log, from) {
            let step = plyrestart::Step {
                m,
                reg,
                t,
                dir: &dir,
                log: &log,
                env,
                grants,
                install: t.command(s.upgrade).to_vec(),
            };
            match plyrestart::handle(ctx, out, &step, &r)? {
                plyrestart::Outcome::Restarted => ran = Ok(Exit::Ok),
                plyrestart::Outcome::Declined => {}
                plyrestart::Outcome::Failed(why) => restart_failed = Some(why),
            }
        }
        let seconds = started.elapsed().as_secs() as i64;
        let after = live::installed_version(ctx, t);
        let waits = matches!(ran, Ok(Exit::Waiting));
        let failure = match (&ran, &after) {
            _ if restart_failed.is_some() => restart_failed.clone(),
            (Err(e), _) => Some(e.clone()),
            (Ok(Exit::Waiting), _) => None,
            (Ok(Exit::Failed), _) => Some("its installer failed".to_string()),
            (Ok(Exit::Ok), None) => Some(format!("{} printed no version", t.version.join(" "))),
            (Ok(Exit::Ok), Some(v)) if v != t.pin() => {
                Some(format!("installed version is {v}, expected {}", t.pin()))
            }
            _ => None,
        };
        let result = if failure.is_some() {
            "failed"
        } else if waits {
            "waiting"
        } else {
            "ok"
        };
        reg.add_step(&Step {
            run_id: run,
            tenant: s.tenant.clone(),
            from_version: s.from.clone(),
            to_version: after.clone(),
            from_tree: info.row.as_ref().and_then(|r| r.installed_tree.clone()),
            to_tree: Some(info.tree.clone()),
            result: result.to_string(),
            backup_path: None,
            log_path: Some(log.display().to_string()),
            seconds,
        })?;
        if waits && failure.is_none() {
            say_waiting(ctx, out, &s.tenant, &log, verb)?;
            let o = waiting_outcome(ctx, &s.tenant, &log);
            ctx.run.borrow_mut().product(&s.tenant, o);
            kept(out, &s.tenant, t, &dir);
            reg.set_state(&s.tenant, "waiting")?;
            waiting.push(s.tenant.clone());
            continue;
        }
        if let Some(why) = failure {
            kept(out, &s.tenant, t, &dir);
            reg.set_state(&s.tenant, "failed")?;
            reg.finish_run(run, "failed")?;
            writeln!(
                out,
                "klug: {} failed: {why}. Its log: {}",
                s.tenant,
                tilde(&log, &ctx.home)
            )
            .map_err(w)?;
            let rest: Vec<&str> = plan.steps[i + 1..]
                .iter()
                .map(|s| s.tenant.as_str())
                .collect();
            if !rest.is_empty() {
                writeln!(out, "  not run: {}", rest.join(" ")).map_err(w)?;
            }
            writeln!(out, "  `klug {verb}` again carries on from {}", s.tenant).map_err(w)?;
            let mut sum = ctx.run.borrow_mut();
            sum.product(
                &s.tenant,
                Outcome::Failed(format!("{why} (log: {})", tilde(&log, &ctx.home))),
            );
            let rest: Vec<String> = rest.iter().map(|s| s.to_string()).collect();
            sum.not_run(&rest, &format!("{} failed first", s.tenant));
            return Ok(1);
        }
        clean(ctx, out, &s.tenant, t, &dir);
        record_ok(ctx, reg, &s.tenant, t, t.pin())?;
        ctx.run
            .borrow_mut()
            .product(&s.tenant, Outcome::Ok(t.pin().to_string()));
        writeln!(out, "  ok: {} {} ({seconds}s)", s.tenant, t.pin()).map_err(w)?;
        after_ok(out, &s.tenant)?;
    }
    let done = if verb == "update" {
        "updated"
    } else {
        "installed"
    };
    if waiting.is_empty() {
        reg.finish_run(run, "ok")?;
        writeln!(out, "klug: run {run} ok, {total} {done}").map_err(w)?;
    } else {
        reg.finish_run(run, &format!("ok, waiting: {}", waiting.join(" ")))?;
        writeln!(
            out,
            "klug: run {run} ok, {} {done}; waiting: {} (`klug {verb}` again once it is ready)",
            total - waiting.len(),
            waiting.join(" ")
        )
        .map_err(w)?;
    }
    Ok(0)
}

/// The line for a product whose installer exited [`WAITING`]; its own
/// reason was on the terminal and is in its log.
pub fn say_waiting(
    ctx: &Ctx,
    out: &mut dyn Write,
    name: &str,
    log: &Path,
    verb: &str,
) -> Result<()> {
    writeln!(
        out,
        "  waiting: {name}: its installer changed nothing and asks to be run again later (exit {WAITING}; why is above and in {}). The others go on; `klug {verb}` again tries it",
        tilde(log, &ctx.home)
    )
    .map_err(|e| e.to_string())
}

/// A waiting product's word for the run's ending: what [`crate::plyrestart`]
/// said when it handled it, else the installer's own reason, in its log.
pub fn waiting_outcome(ctx: &Ctx, name: &str, log: &Path) -> Outcome {
    let said = ctx
        .run
        .borrow()
        .outcome(name)
        .filter(|o| matches!(o, Outcome::Waiting(_)));
    said.unwrap_or_else(|| {
        Outcome::Waiting(format!(
            "its installer changed nothing and asks to wait (log: {})",
            tilde(log, &ctx.home)
        ))
    })
}

/// `klug adopt`: records what is installed when it is the pinned version.
/// Nothing runs.
pub fn adopt(ctx: &Ctx, out: &mut dyn Write, only: &[String]) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open(&ctx.klug_home)?;
    let names: Vec<String> = if only.is_empty() {
        let mut v = Vec::new();
        for n in m.names() {
            if Info::gather(ctx, &reg, &n, m.get(&n)?)?.selected {
                v.push(n);
            }
        }
        v
    } else {
        for n in only {
            m.get(n)?;
        }
        only.to_vec()
    };
    let mut adopted = Vec::new();
    let mut refused = false;
    for n in &names {
        let t = m.get(n)?;
        match live::installed_version(ctx, t) {
            None => writeln!(out, "  {n}: not installed, nothing to adopt").map_err(w)?,
            Some(v) if v != t.pin() => {
                refused = true;
                // Still in its old folder: moving it ended (src/migrate.rs).
                let how = match crate::migrate::unmoved(ctx, n) {
                    Some(_) => crate::migrate::ended_line(n),
                    None => format!("`klug install {n}` installs the pin"),
                };
                writeln!(
                    out,
                    "  {n}: installed {v} is not the pin {}; not adopted ({how})",
                    t.tag
                )
                .map_err(w)?;
            }
            Some(v) => {
                record_ok(ctx, &reg, n, t, &v)?;
                ctx.run.borrow_mut().product(n, Outcome::Adopted(v.clone()));
                adopted.push(n.clone());
                writeln!(out, "  {n}: adopted {v}").map_err(w)?;
            }
        }
    }
    if !adopted.is_empty() {
        let run = reg.start_run(&hostname(), &format!("adopt {}", adopted.join(" ")))?;
        for n in &adopted {
            let row = reg.tenant(n)?.unwrap_or_default();
            reg.add_step(&Step {
                run_id: run,
                tenant: n.clone(),
                from_version: row.installed_version.clone(),
                to_version: row.installed_version,
                from_tree: None,
                to_tree: row.installed_tree,
                result: "adopted".to_string(),
                backup_path: None,
                log_path: None,
                seconds: 0,
            })?;
        }
        reg.finish_run(run, "ok")?;
    }
    writeln!(out, "klug adopt: {} adopted", adopted.len()).map_err(w)?;
    // Refusing a tenant the user named is a failure; in a sweep it is a note.
    Ok(if refused && !only.is_empty() { 1 } else { 0 })
}
