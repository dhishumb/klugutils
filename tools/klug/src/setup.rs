//! `klug setup [products...]` and `klug update`: one command that brings a
//! machine to what this checkout pins, the first time and every time
//! after. setup selects the products it is given, then does what update
//! does:
//!
//! 1. the code: on `main` with nothing uncommitted under products/ or
//!    tools/, `git pull --ff-only` (bounded, no prompts; `--no-pull` skips
//!    it); when klug's own source came in, the new klug carries on (the
//!    `./klug` shim rebuilds it). Then the release check
//!    ([`migrate::check_release`]): `main`, or exactly a `klug-*` tag.
//! 2. the plan: the selected products install or upgrade (`klug
//!    install`'s plan); one installed outside klug at its pin is adopted.
//!    One whose files are still in its old folder (and `<root>/data/<t>`
//!    is not there) is left alone with a `needs you:` line: moving old
//!    folders ended with the `last-migrate` tag (src/migrate.rs); the
//!    others carry on.
//!    Every password comes before anything is built: Linux's keyring (3.),
//!    macOS's login keychain (5., before the first installer), and
//!    Earwig's administrator password when its step will need one
//!    ([`crate::admin::AtStart`], decided here): with one of the other two
//!    when the run asks it (one prompt, offered to sudo once), else on its
//!    own right here. Earwig then goes first and its step runs right
//!    after it ([`crate::admin::admin_early`]).
//! 3. Linux: the login keyring, made or unlocked inline when a product
//!    about to run needs it ([`keyring`]).
//! 4. (moving old folders: ended), 5. install/upgrade, 6. status,
//!    7. verify against the snapshot taken before anything changed.
//!
//! It stops at the first failure with one line and "run it again": every
//! step is the existing command's, so a second run carries on from where
//! the first stopped. Nothing changed: it says so quickly and exits 0.
//! A product never selected here is never looked at.

use std::io::Write;
use std::time::Duration;

use crate::install::{execute, installer_env, show_plan};
use crate::layout;
use crate::live::{Info, git};
use crate::manifest::Manifest;
use crate::migrate::{self, ALLOW_UNRELEASED, State};
use crate::plan::{self, Plan};
use crate::registry::Registry;
use crate::util::{Result, capture};
use crate::{Ctx, flags, grant, keyring, privacy, snapshot};

fn w(e: std::io::Error) -> String {
    e.to_string()
}

struct Opts {
    /// `setup` or `update`.
    verb: &'static str,
    names: Vec<String>,
    pull: bool,
    fetch: bool,
    dry: bool,
    allow: bool,
    /// `--no-repair`: the closing check only reports.
    no_repair: bool,
    /// Earwig's step after an install (`--no-admin`, `--no-shell`, ...).
    auto: crate::admin::Auto,
    /// The arguments as given (for the new klug after a pull).
    args: Vec<String>,
}

/// `klug setup [products...] [--no-pull] [--dry-run] [--no-repair]
/// [--allow-unreleased] [--no-admin|--admin] [--no-shell|--shell]`.
pub fn setup(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let mut known = vec!["--no-pull", "--dry-run", "--no-repair"];
    known.extend(ALLOW_UNRELEASED);
    known.extend(crate::admin::AUTO_FLAGS);
    let (fl, names) = flags(rest, &known)?;
    let auto = crate::admin::Auto::from_flags(&fl, &names)?;
    run(
        ctx,
        out,
        Opts {
            verb: "setup",
            names,
            pull: !fl.iter().any(|f| f == "--no-pull"),
            fetch: false,
            dry: fl.iter().any(|f| f == "--dry-run"),
            allow: fl.iter().any(|f| ALLOW_UNRELEASED.contains(&f.as_str())),
            no_repair: fl.iter().any(|f| f == "--no-repair"),
            auto,
            args: rest.to_vec(),
        },
    )
}

/// `klug update [--no-pull] [--fetch] [--dry-run] [--no-repair]
/// [--allow-unreleased] [--no-admin|--admin] [--no-shell|--shell]`.
pub fn update(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let mut known = vec!["--no-pull", "--fetch", "--dry-run", "--no-repair"];
    known.extend(ALLOW_UNRELEASED);
    known.extend(crate::admin::AUTO_FLAGS);
    let (fl, names) = flags(rest, &known)?;
    if !names.is_empty() {
        return Err(
            "usage: klug update [--no-pull] [--fetch] [--dry-run] [--no-repair] [--allow-unreleased] [--no-admin|--admin] [--no-shell|--shell] (it looks at every selected product; `klug setup <t>` adds one)"
                .to_string(),
        );
    }
    let auto = crate::admin::Auto::from_flags(&fl, &names)?;
    run(
        ctx,
        out,
        Opts {
            verb: "update",
            names,
            pull: !fl.iter().any(|f| f == "--no-pull"),
            fetch: fl.iter().any(|f| f == "--fetch"),
            dry: fl.iter().any(|f| f == "--dry-run"),
            allow: fl.iter().any(|f| ALLOW_UNRELEASED.contains(&f.as_str())),
            no_repair: fl.iter().any(|f| f == "--no-repair"),
            auto,
            args: rest.to_vec(),
        },
    )
}

/// The numbered phase headers.
struct Phases(usize);

impl Phases {
    fn next(&mut self, out: &mut dyn Write, what: &str) -> Result<()> {
        self.0 += 1;
        writeln!(out, "== {}. {what}", self.0).map_err(w)
    }
}

/// One line, then the way on; exit 1. The reason goes in the ending too,
/// unless a product's line there already says it.
fn stop(ctx: &Ctx, out: &mut dyn Write, verb: &str, why: &str) -> Result<i32> {
    writeln!(
        out,
        "klug {verb}: stopped: {why}. Run `./klug {verb}` again once it is fixed"
    )
    .map_err(w)?;
    if !why.contains("(the lines above say why)") && !why.contains("(above, and `./klug history`)")
    {
        ctx.run.borrow_mut().stop(why);
    }
    Ok(1)
}

fn run(ctx: &Ctx, out: &mut dyn Write, mut o: Opts) -> Result<i32> {
    let verb = o.verb;
    let mut ph = Phases(0);
    if !o.dry {
        ctx.run.borrow_mut().started = true;
    }

    // A locked login keychain is settled first: everything below uses it.
    if !o.dry
        && let Some(why) = crate::grant::unlocked_first(ctx, out)?
    {
        return stop(ctx, out, verb, &why);
    }

    // 1. the code
    ph.next(out, "the code")?;
    let mut pulled = false;
    if o.pull && !o.dry {
        match pull(ctx, out, &o)? {
            Pulled::Go(p) => pulled = p,
            Pulled::Stop(why) => return stop(ctx, out, verb, &why),
            Pulled::Ran(code) => {
                ctx.run.borrow_mut().handed_off = true;
                return Ok(code);
            }
        }
    } else if o.dry {
        writeln!(out, "  pull: not with --dry-run").map_err(w)?;
    } else {
        writeln!(out, "  pull: skipped (--no-pull)").map_err(w)?;
    }
    if !pulled {
        if o.fetch {
            git(ctx, &["fetch", "--quiet"])?;
        }
        if let Some((r, n)) = crate::update::behind(ctx)
            && n > 0
        {
            writeln!(
                out,
                "  note: this checkout is {n} commit{} behind {r}{}; `git pull` brings {} in",
                if n == 1 { "" } else { "s" },
                if o.fetch {
                    ""
                } else {
                    " (as of the last fetch)"
                },
                if n == 1 { "it" } else { "them" }
            )
            .map_err(w)?;
        }
    }
    if o.allow {
        writeln!(out, "  release: not checked (--allow-unreleased)").map_err(w)?;
    } else {
        match migrate::check_release(ctx) {
            Ok(at) => writeln!(out, "  release: {at}").map_err(w)?,
            Err(why) if o.dry => writeln!(out, "  release: FAILS: {why}").map_err(w)?,
            Err(why) => {
                return stop(
                    ctx,
                    out,
                    verb,
                    &format!(
                        "this checkout is not a release: {why}; --allow-unreleased installs it anyway"
                    ),
                );
            }
        }
    }

    // What is selected.
    let m = Manifest::load(&ctx.repo)?;
    if !o.names.is_empty() {
        if o.dry {
            for n in &o.names {
                m.get(n)?;
            }
            writeln!(out, "  would select: {}", o.names.join(" ")).map_err(w)?;
        } else {
            write!(out, "  ").map_err(w)?;
            crate::select(ctx, out, &o.names, true)?;
        }
    }
    let reg = if o.dry {
        Registry::open_read(&ctx.klug_home)?
    } else {
        Registry::open(&ctx.klug_home)?
    };
    let mut selected = Vec::new();
    let mut explicit = Vec::new();
    for n in m.names() {
        let info = Info::gather(ctx, &reg, &n, m.get(&n)?)?;
        let named = o.dry && o.names.contains(&n);
        if info.selected || named {
            if named || info.row.as_ref().and_then(|r| r.selected) == Some(true) {
                explicit.push(n.clone());
            }
            selected.push(n);
        }
    }
    if selected.is_empty() {
        writeln!(
            out,
            "klug {verb}: nothing is selected here; name the products: `./klug setup ply kludge`"
        )
        .map_err(w)?;
        let mut run = ctx.run.borrow_mut();
        run.stop("nothing is selected here");
        run.next(
            crate::summary::NEXT_FAILED,
            "./klug setup ply kludge   (name your products)",
        );
        return Ok(if verb == "setup" { 1 } else { 0 });
    }
    writeln!(out, "  selected here: {}", selected.join(" ")).map_err(w)?;
    if ctx.os == "linux" {
        display(ctx, out)?;
    }

    // 2. the plan
    ph.next(out, "the plan")?;
    let work = Work::find(ctx, &m, &reg, &selected, &explicit)?;
    work.show(out, &ctx.home, &ctx.klug_home)?;
    // The precheck: a product whose build would fail on what this machine
    // lacks is left out now, with the fix; the others go on.
    if !o.dry {
        crate::precheck::say(ctx, out, &work.plan.blocked)?;
    } else if !work.plan.blocked.is_empty() {
        for b in &work.plan.blocked {
            writeln!(out, "  precheck: {}; fix: {}", b.what, b.fix).map_err(w)?;
        }
    }
    let held: Vec<String> = work.plan.blocked.iter().map(|b| b.tenant.clone()).collect();
    // Earwig's steps (its password at the start, its shell and capture
    // steps) only for an Earwig this run does not leave out.
    let active: Vec<String> = selected
        .iter()
        .filter(|n| !held.contains(n))
        .cloned()
        .collect();
    // A product with both folders never holds up the others. One whose
    // program and installer use the new folder when both are there is
    // updated as usual (its old folder is the closing check's); any other
    // is left alone, this product only.
    if !work.conflicts.is_empty() {
        writeln!(
            out,
            "  skipped: {}: both the old and the new folder are there, and it may use the old one; the others go on (`./klug check` says what to do)",
            work.conflicts.join(" ")
        )
        .map_err(w)?;
        ctx.run.borrow_mut().not_run(
            &work.conflicts,
            "its old and new folders are both there (the check below says which to keep)",
        );
    }
    // Files still in an old folder: moving them ended (src/migrate.rs).
    // Left alone, this product only.
    if !o.dry {
        migrate::skip_unmoved(ctx, &work.plan.unmoved);
    }
    if o.dry {
        return Ok(0);
    }
    // Earwig's administrator password, when its step will need one: decided
    // here; asked before anything is built, with the login keyring's
    // (Linux, below) or keychain's (macOS, in apply) password when the run
    // asks one (one prompt), else on its own. Held (sudo's timestamp kept
    // fresh) until run returns. Then Earwig's step runs as soon as Earwig
    // is the build this run wants (admin::admin_early).
    let will_install: Vec<String> = work
        .plan
        .steps
        .iter()
        .map(|s| s.tenant.clone())
        .chain(work.adopt.iter().cloned())
        .collect();
    let mut at =
        crate::admin::AtStart::decide(ctx, out, &m, &reg, &active, &will_install, &o.auto)?;
    o.auto.start = at.start();
    if work.is_empty() {
        at.ask(ctx, out, &reg, None, false)?;
        o.auto.start = at.start();
        crate::admin::admin_early(ctx, out, &m, &reg, &active, &mut o.auto)?;
        if held.is_empty() {
            writeln!(
                out,
                "klug {verb}: nothing to do: every selected product is current"
            )
            .map_err(w)?;
        } else {
            writeln!(
                out,
                "klug {verb}: nothing installed: {} left out by the precheck (above), every other selected product is current",
                held.join(" ")
            )
            .map_err(w)?;
        }
        ctx.run.borrow_mut().current(&selected);
        migrate::ply_link_retry(ctx, out, &m, &reg)?;
        grant::settle(ctx, out, &m, &reg, &selected, None, true);
        privacy::after_run(ctx, out);
        closing_check(ctx, out, &mut ph, &m, &selected, &o)?;
        earwig_step(ctx, out, &mut ph, &m, &reg, &active, &o)?;
        return Ok(0);
    }

    // 3. the login keyring (Linux)
    let mut about: Vec<String> = Vec::new();
    for s in &work.plan.steps {
        if !about.contains(&s.tenant) {
            about.push(s.tenant.clone());
        }
    }
    let need: Vec<String> = about
        .iter()
        .filter(|n| keyring::needs(ctx, n))
        .cloned()
        .collect();
    if !need.is_empty() {
        ph.next(
            out,
            &format!("the login keyring ({} need it)", need.join(" ")),
        )?;
        let (ok, login) = keyring::ensure_sharing(ctx, out, at.wants())?;
        if !ok {
            ctx.run
                .borrow_mut()
                .next(crate::summary::NEXT_KEYRING, "./klug keyring");
            return stop(
                ctx,
                out,
                verb,
                "the login keyring is not unlocked, so nothing was installed (`./klug keyring` says why)",
            );
        }
        at.ask(
            ctx,
            out,
            &reg,
            login.as_ref().map(|p| p.as_str()),
            login.is_some(),
        )?;
    }
    // macOS asks it with the login keychain password, in apply; any other
    // run here, on its own.
    let planned: Vec<String> = work.plan.steps.iter().map(|s| s.tenant.clone()).collect();
    if !grant::wanted(ctx, &m, &planned) {
        at.ask(ctx, out, &reg, None, false)?;
    }
    o.auto.start = at.start();
    // What verify compares with: taken before anything changes. (Earwig's
    // step, which may run before verify, only makes its `system` paths
    // appear, which verify expects.)
    let snap = migrate::free_name(|n| snapshot::exists(ctx, n), verb);
    write!(out, "  ").map_err(w)?;
    snapshot::write(ctx, out, &snap, None)?;

    // 5. install and upgrade
    ph.next(out, "install and upgrade")?;
    if !work.adopt.is_empty() {
        crate::install::adopt(ctx, out, &work.adopt)?;
    }
    let reg = Registry::open(&ctx.klug_home)?;
    let mut after = Work::find(ctx, &m, &reg, &selected, &explicit)?;
    if after.plan.steps.is_empty() {
        at.ask(ctx, out, &reg, None, false)?;
        o.auto.start = at.start();
        crate::admin::admin_early(ctx, out, &m, &reg, &active, &mut o.auto)?;
        migrate::ply_link_retry(ctx, out, &m, &reg)?;
        grant::settle(ctx, out, &m, &reg, &selected, None, true);
        privacy::after_run(ctx, out);
    } else {
        if ctx.os == "macos" && !layout::scratch(ctx) && after.plan.steps.iter().any(|s| !s.upgrade)
        {
            // A first install starts on the one certificate, as `klug
            // install` on a new machine does.
            crate::identity::ensure(ctx, out, &m)?;
        }
        let code = apply(
            ctx,
            out,
            &m,
            &reg,
            &mut after.plan,
            verb,
            &active,
            &mut at,
            &mut o.auto,
        )?;
        if code != 0 {
            return stop(
                ctx,
                out,
                verb,
                "the install did not finish (the lines above say why)",
            );
        }
    }

    // 6. status
    ph.next(out, "status")?;
    crate::status(ctx, out, false)?;
    let mut bad = Vec::new();
    let mut waiting = Vec::new();
    let mut unmoved = Vec::new();
    for n in &selected {
        // Its files are still in its old folder: left alone (above), not
        // a failure of this run.
        if migrate::unmoved(ctx, n).is_some() {
            unmoved.push(n.clone());
            continue;
        }
        // Left out by the precheck: said there, and in the ending.
        if held.contains(n) {
            continue;
        }
        let info = Info::gather(ctx, &reg, n, m.get(n)?)?;
        match info.state().as_str() {
            "failed" => bad.push(format!("{n} failed")),
            "never" if explicit.contains(n) => bad.push(format!("{n} is not installed")),
            "waiting" => waiting.push(n.clone()),
            _ => {}
        }
    }

    ctx.run.borrow_mut().current(&selected);

    // 7. verify
    ph.next(out, &format!("verify against {snap}"))?;
    let code = snapshot::verify(ctx, out, Some(&snap))?;
    if !bad.is_empty() {
        return stop(ctx, out, verb, &bad.join("; "));
    }
    if code != 0 {
        return stop(
            ctx,
            out,
            verb,
            "verify found differences (the FAIL lines above)",
        );
    }
    // 8. check
    closing_check(ctx, out, &mut ph, &m, &selected, &o)?;
    earwig_step(ctx, out, &mut ph, &m, &reg, &active, &o)?;
    if !unmoved.is_empty() {
        writeln!(
            out,
            "klug {verb}: done; left alone: {} (its files are still in its old folder; the ending says how to move them)",
            unmoved.join(" ")
        )
        .map_err(w)?;
    } else if !held.is_empty() {
        writeln!(
            out,
            "klug {verb}: done; left out by the precheck: {} (the ending says what to do)",
            held.join(" ")
        )
        .map_err(w)?;
    } else if waiting.is_empty() {
        writeln!(out, "klug {verb}: done; every selected product is current").map_err(w)?;
    } else {
        writeln!(
            out,
            "klug {verb}: done; waiting: {} (its installer said why; `./klug {verb}` again once it is ready)",
            waiting.join(" ")
        )
        .map_err(w)?;
    }
    Ok(0)
}

/// What setup/update would do with the selected products. One whose
/// files are still in its old folder is in `plan.unmoved`, left alone.
struct Work {
    /// Old and new folders both there, and the product may use the old
    /// one: left alone this run (none of the seven today).
    conflicts: Vec<String>,
    /// Installed outside klug at the pin: recorded, nothing runs.
    adopt: Vec<String>,
    /// The installs and upgrades of the others.
    plan: Plan,
}

impl Work {
    fn find(
        ctx: &Ctx,
        m: &Manifest,
        reg: &Registry,
        selected: &[String],
        explicit: &[String],
    ) -> Result<Work> {
        let products: Vec<String> = selected
            .iter()
            .filter(|n| layout::product(n).is_some())
            .cloned()
            .collect();
        let items = if products.is_empty() {
            Vec::new()
        } else {
            migrate::detect(ctx, m, reg, &products)?
        };
        // Both folders there: only one whose program and installer may
        // use the old folder is held back ([`layout::NEW_WINS`]).
        let conflicts: Vec<String> = items
            .iter()
            .filter(|i| matches!(i.state, State::Conflict(_)))
            .filter(|i| !layout::NEW_WINS.contains(&i.name.as_str()))
            .map(|i| i.name.clone())
            .collect();
        let rest: Vec<String> = selected
            .iter()
            .filter(|n| !conflicts.contains(n))
            .cloned()
            .collect();
        let mut plan = if rest.is_empty() {
            Plan::default()
        } else {
            plan::make(ctx, m, reg, &rest)?
        };
        // A product not installed is installed only when this machine chose
        // it (`klug setup <t>`, `klug select`, the new-machine question),
        // never because klug.toml makes it a default.
        let fresh: Vec<String> = plan
            .steps
            .iter()
            .filter(|s| !s.upgrade && !explicit.contains(&s.tenant))
            .map(|s| s.tenant.clone())
            .collect();
        for n in &fresh {
            plan.notes.push(format!(
                "{n} is not installed and was never chosen here; left alone (`./klug setup {n}` installs it)"
            ));
        }
        plan.steps.retain(|s| !fresh.contains(&s.tenant));
        // What a build needs and this machine lacks: left out before
        // anything is asked or built (src/precheck.rs).
        crate::precheck::hold_back(ctx, m, &mut plan);
        let adopt = plan
            .current
            .iter()
            .filter(|(_, note)| note.contains("`klug adopt"))
            .map(|(n, _)| n.clone())
            .collect();
        Ok(Work {
            conflicts,
            adopt,
            plan,
        })
    }

    fn is_empty(&self) -> bool {
        self.adopt.is_empty() && self.plan.steps.is_empty()
    }

    fn show(
        &self,
        out: &mut dyn Write,
        home: &std::path::Path,
        root: &std::path::Path,
    ) -> Result<()> {
        let _ = (home, root);
        if !self.adopt.is_empty() {
            writeln!(
                out,
                "  adopt: {} (installed outside klug at the pin; recorded, nothing runs)",
                self.adopt.join(" ")
            )
            .map_err(w)?;
        }
        show_plan(out, &self.plan)
    }
}

/// The last phase: `klug check`, and what it puts right by itself
/// (src/check.rs). A product whose running build its installer switches in
/// place (Tatami on Linux) has its installer run again, as an upgrade; a
/// plyd on an older build gets Ply's own restart question. Never fails the
/// run: what is left is in the ending.
fn closing_check(
    ctx: &Ctx,
    out: &mut dyn Write,
    ph: &mut Phases,
    m: &Manifest,
    selected: &[String],
    o: &Opts,
) -> Result<()> {
    ph.next(
        out,
        if o.no_repair {
            "check (--no-repair: it only reports)"
        } else {
            "check"
        },
    )?;
    let f = crate::check::after_run(ctx, out, selected, o.no_repair);
    if !f.swap.is_empty() {
        let reg = Registry::open(&ctx.klug_home)?;
        let mut p = plan::make(ctx, m, &reg, &f.swap)?;
        p.steps.clear();
        p.current.clear();
        p.warnings.clear();
        p.notes.clear();
        for n in &f.swap {
            p.steps.push(plan::Step {
                tenant: n.clone(),
                upgrade: true,
                from: p.info.get(n).and_then(|i| i.installed.clone()),
                to: m.get(n)?.pin().to_string(),
                reasons: vec![
                    "what runs is a replaced build: its installer switches it in place".to_string(),
                ],
            });
        }
        writeln!(
            out,
            "  {}: its installer runs again to switch what runs in place",
            f.swap.join(" ")
        )
        .map_err(w)?;
        // Nothing of Earwig's administrator step here: asked and done (or
        // not) earlier in the run.
        let mut auto = crate::admin::Auto {
            start: crate::admin::Start::NotAsked,
            ..o.auto.clone()
        };
        let mut at = crate::admin::AtStart::default();
        if apply(
            ctx, out, m, &reg, &mut p, o.verb, selected, &mut at, &mut auto,
        )? == 0
        {
            let mut run = ctx.run.borrow_mut();
            for n in &f.swap {
                if matches!(run.outcome(n), Some(crate::summary::Outcome::Ok(_))) {
                    run.repaired(&format!("{n}: switched in place to the installed build"));
                }
            }
        }
    }
    if !f.ply.is_empty() {
        crate::check::restart_ply(ctx, out, &f.ply)?;
    }
    Ok(())
}

/// The last phase when Earwig is selected and installed (macOS, Linux): its
/// shell integration and packet capture, each when not set up yet
/// ([`crate::admin::after_install`]). After verify and check. When this run
/// installed Earwig, both were done right after its install
/// ([`crate::admin::after_earwig_install`]) and are not repeated; the sudo
/// step never asks a password here.
fn earwig_step(
    ctx: &Ctx,
    out: &mut dyn Write,
    ph: &mut Phases,
    m: &Manifest,
    reg: &Registry,
    selected: &[String],
    o: &Opts,
) -> Result<()> {
    if !crate::admin::after_install_applies(ctx, m, reg, selected, &o.auto)? {
        return Ok(());
    }
    ph.next(out, "earwig: shell integration and packet capture")?;
    crate::admin::after_install(ctx, out, m, reg, selected, &o.auto)
}

/// `klug update`'s install step (and setup's): each step through its
/// installer, the grants answered on macOS, then Ply's old-folder link
/// asked about again and the privacy grants checked.
#[allow(clippy::too_many_arguments)]
fn apply(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    p: &mut Plan,
    verb: &str,
    selected: &[String],
    at: &mut crate::admin::AtStart,
    auto: &mut crate::admin::Auto,
) -> Result<i32> {
    let tenants: Vec<String> = p.steps.iter().map(|s| s.tenant.clone()).collect();
    let asked = grant::wanted(ctx, m, &tenants);
    // Earwig's administrator password still to ask: with the keychain's.
    let asking = at.wants();
    let grants = grant::begin_sharing(ctx, out, m, reg, &tenants, at)?;
    if asking {
        auto.start = at.start();
    }
    // Earwig's step as soon as Earwig is the build this run wants: first
    // in the plan and right after it, or now when it is current.
    if !crate::admin::earwig_first(out, m, p, auto)? {
        crate::admin::admin_early(ctx, out, m, reg, selected, auto)?;
    }
    let mut env = installer_env(ctx, m, reg, false)?;
    if let Some(g) = &grants {
        env.extend(g.env());
    }
    let code = execute(
        ctx,
        out,
        m,
        reg,
        p,
        verb,
        &env,
        grants.as_ref(),
        &mut |out: &mut dyn Write, t: &str| {
            if t == crate::admin::TENANT {
                crate::admin::after_earwig_install(ctx, out, m, reg, selected, auto)?;
            }
            Ok(())
        },
    )?;
    // What an earlier run without the password (or a program no installer
    // sent) left owed, with this run's password; asked here only when the
    // installers' step didn't ask it.
    grant::settle(ctx, out, m, reg, selected, grants.as_ref(), !asked);
    drop(grants);
    migrate::ply_link_retry(ctx, out, m, reg)?;
    // An install that ends untrusted is not finished (grant-once.md).
    privacy::after_run(ctx, out);
    Ok(code)
}

// ---------------------------------------------------------------- display

/// Linux: a DISPLAY that names no X server here (a shell that kept `:0`
/// while the desktop is `:1`) is replaced, for this run's children, by the
/// only X server there is. Unset is left unset (a terminal over ssh).
fn display(ctx: &Ctx, out: &mut dyn Write) -> Result<()> {
    let Some(d) = ctx.var("DISPLAY").filter(|d| !d.is_empty()) else {
        return Ok(());
    };
    let Some(n) = local_display(&d) else {
        return Ok(());
    };
    let Some(have) = ctx.probe.x_displays() else {
        return Ok(());
    };
    if have.contains(&n) {
        return Ok(());
    }
    match have.as_slice() {
        [one] => {
            let new = format!(":{one}");
            ctx.set_override("DISPLAY", &new);
            writeln!(
                out,
                "  display: DISPLAY={d} has no X server here (no /tmp/.X11-unix/X{n}); the installers get DISPLAY={new}, the only one"
            )
            .map_err(w)?;
        }
        [] => writeln!(
            out,
            "  display: DISPLAY={d} has no X server here, and none runs; left as it is"
        )
        .map_err(w)?,
        many => writeln!(
            out,
            "  display: DISPLAY={d} has no X server here; {} run: set DISPLAY to yours",
            many.iter()
                .map(|n| format!(":{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .map_err(w)?,
    }
    Ok(())
}

/// The display number of a local DISPLAY (`:1`, `:1.0`, `unix:1`).
fn local_display(d: &str) -> Option<u32> {
    let rest = d.strip_prefix("unix").unwrap_or(d).strip_prefix(':')?;
    rest.split('.').next()?.parse().ok()
}

// ---------------------------------------------------------------- pull

enum Pulled {
    /// Carry on; whether it pulled something.
    Go(bool),
    /// Diverged, or a pull that would overwrite something: why.
    Stop(String),
    /// The new klug ran in this one's place and exited with this code.
    Ran(i32),
}

/// How long a pull may take.
const PULL_LIMIT: Duration = Duration::from_secs(120);

/// Whether a git command exits 0.
fn git_ok(ctx: &Ctx, args: &[&str]) -> bool {
    git(ctx, args).is_ok()
}

/// Step 1: `git pull --ff-only` when on `main` with nothing uncommitted in
/// what klug builds; any other checkout is left as it is (the release
/// check then says whether it installs).
fn pull(ctx: &Ctx, out: &mut dyn Write, o: &Opts) -> Result<Pulled> {
    let say = |out: &mut dyn Write, s: &str| writeln!(out, "  pull: {s}").map_err(w);
    match git(ctx, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(b) if b == "main" => {}
        Ok(b) => {
            say(
                out,
                &format!("not pulling: HEAD is on branch {b}, not main"),
            )?;
            return Ok(Pulled::Go(false));
        }
        Err(_) => {
            say(out, "not pulling: HEAD is detached, not on main")?;
            return Ok(Pulled::Go(false));
        }
    }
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
    )?;
    if !dirty.is_empty() {
        say(
            out,
            "not pulling: uncommitted changes under products/, tools/ or klug.toml",
        )?;
        return Ok(Pulled::Go(false));
    }
    let Ok(upstream) = git(ctx, &["rev-parse", "--abbrev-ref", "main@{upstream}"]) else {
        say(
            out,
            "not pulling: main has no upstream branch (`git branch -u origin/main` sets one)",
        )?;
        return Ok(Pulled::Go(false));
    };
    let old = git(ctx, &["rev-parse", "HEAD"])?;
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(&ctx.repo)
        .args(["pull", "--ff-only", "--quiet"]);
    ctx.child_env(&mut cmd);
    // Never a prompt: no password, no passphrase, no host-key question.
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if ctx.var("GIT_SSH_COMMAND").is_none() && git(ctx, &["config", "core.sshCommand"]).is_err() {
        cmd.env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=20",
        );
    }
    let res = capture(cmd, PULL_LIMIT);
    let failed = match res {
        Ok((true, _)) => None,
        Ok((false, text)) => Some(text),
        Err(e) => Some(e),
    };
    if let Some(text) = failed {
        let first = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no answer")
            .to_string();
        let ahead = git(ctx, &["rev-list", "--count", &format!("{upstream}..HEAD")])
            .ok()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
        let behind = git(ctx, &["rev-list", "--count", &format!("HEAD..{upstream}")])
            .ok()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
        if ahead > 0 && behind > 0 {
            return Ok(Pulled::Stop(format!(
                "main and {upstream} have diverged ({ahead} commit{} here, {behind} there), so nothing was pulled: `git pull --rebase` (or look with `git log`)",
                if ahead == 1 { "" } else { "s" }
            )));
        }
        if text.contains("would be overwritten") || text.contains("untracked working tree") {
            return Ok(Pulled::Stop(format!(
                "git pull refused: {first} (`git status`)"
            )));
        }
        say(
            out,
            &format!("could not pull from {upstream} ({first}); carrying on with the code here"),
        )?;
        return Ok(Pulled::Go(false));
    }
    let new = git(ctx, &["rev-parse", "HEAD"])?;
    if new == old {
        say(out, &format!("already up to date with {upstream}"))?;
        return Ok(Pulled::Go(false));
    }
    let n = git(ctx, &["rev-list", "--count", &format!("{old}..{new}")]).unwrap_or_default();
    say(
        out,
        &format!(
            "pulled {}..{} from {upstream} ({n} commit{})",
            &old[..old.len().min(7)],
            &new[..new.len().min(7)],
            if n == "1" { "" } else { "s" }
        ),
    )?;
    // klug's own source came in: the new klug does the rest, never this
    // one against the new pins.
    if !git_ok(ctx, &["diff", "--quiet", &old, &new, "--", "tools/klug"]) {
        let shim = ctx.repo.join("klug");
        let mut args = vec![o.verb.to_string()];
        args.extend(o.args.iter().filter(|a| *a != "--no-pull").cloned());
        args.push("--no-pull".to_string());
        say(
            out,
            "klug's own source changed: the new klug carries on (./klug rebuilds it)",
        )?;
        out.flush().map_err(w)?;
        return match ctx.probe.rerun(&shim, &args, &ctx.child_vars()) {
            Ok(code) => Ok(Pulled::Ran(code)),
            Err(e) => Ok(Pulled::Stop(format!(
                "klug's source changed and the new klug could not start ({e}): run `./klug {} --no-pull`",
                o.verb
            ))),
        };
    }
    Ok(Pulled::Go(true))
}

#[cfg(test)]
mod tests {
    use super::local_display;

    #[test]
    fn local_displays() {
        assert_eq!(local_display(":1"), Some(1));
        assert_eq!(local_display(":0.0"), Some(0));
        assert_eq!(local_display("unix:2"), Some(2));
        assert_eq!(local_display("host:0"), None);
        assert_eq!(local_display("wayland-0"), None);
    }
}
