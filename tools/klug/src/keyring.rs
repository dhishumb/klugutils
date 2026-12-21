//! `klug keyring [--check]` (Linux): the login keyring the products keep
//! their store keys in, and the guard `install`, `migrate`, `update` and
//! `setup` run before an installer that needs it.
//!
//! Kludge, Issei, Ermine and Pluck keep their store key in the Secret
//! Service. With no unlocked default collection Kludge, Issei and Pluck
//! refuse and roll back, and Ermine's `store unlock` asks gcr for a new
//! keyring: its dialog grabs the keyboard for two minutes (megabox,
//! 2026-11-27). So klug never runs one of those installers then: it stops
//! first and names `klug keyring`, which makes or unlocks "Login" with the
//! login password through `gnome-keyring-daemon --replace --unlock
//! --components=secrets` (plain `--unlock` starts a stray second daemon,
//! `--start --unlock` is refused). Reading the state never prompts: the
//! bus daemon is asked who owns the service, and the default collection's
//! `Locked` property is read with auto-start off.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use crate::Ctx;
use crate::install::session_env;
use crate::layout;
use crate::probe::{Collection, Keyring};
use crate::util::{Result, tilde};
use zeroize::Zeroizing;

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// The products whose installer needs the login keyring on Linux, always.
/// Yoink needs it only once it has a vault ([`needs`]); Ply keeps a 0600
/// key file without one; Tatami keeps no key.
pub const ALWAYS: [&str; 4] = ["kludge", "issei", "ermine", "pluck"];

/// Whether `name`'s installer needs an unlocked login keyring here.
pub fn needs(ctx: &Ctx, name: &str) -> bool {
    if ctx.os != "linux" {
        return false;
    }
    if ALWAYS.contains(&name) {
        return true;
    }
    name == "yoink" && yoink_vault(ctx)
}

/// Whether Yoink has a vault (1.x's vault.yoink, or 2.0's vault.db and
/// vault.key) in its old or new folder: its installer's `store unlock`
/// then reads the key. With none it installs without one.
fn yoink_vault(ctx: &Ctx) -> bool {
    let Some(l) = layout::layout(ctx, "yoink") else {
        return false;
    };
    let mut dirs = l.present();
    if l.new_exists() {
        dirs.push(l.new.clone());
    }
    dirs.iter().any(|d| {
        ["vault.yoink", "vault.db", "vault.key"]
            .iter()
            .any(|f| d.join(f).exists())
    })
}

/// The keyring as it is now, on the session every installer gets.
pub fn state(ctx: &Ctx) -> Keyring {
    let session = session_env(ctx);
    let none = |c| Keyring {
        collection: c,
        owner: None,
        daemons: Vec::new(),
        prompters: Vec::new(),
    };
    if !session.iter().any(|(k, _)| k == "DBUS_SESSION_BUS_ADDRESS") {
        return none(Collection::NoBus);
    }
    let mut env = ctx.child_vars();
    env.extend(session);
    ctx.probe.keyring(&env).unwrap_or_else(|| {
        none(Collection::Unknown(
            "the Secret Service can't be asked here".to_string(),
        ))
    })
}

/// Unlocked, and no keyring dialog up.
pub fn ready(k: &Keyring) -> bool {
    k.collection == Collection::Unlocked && k.prompters.is_empty()
}

/// What is wrong, as the end of a sentence ("..., and {why}").
pub fn why(k: &Keyring) -> String {
    if !k.prompters.is_empty() && k.collection == Collection::Unlocked {
        return format!(
            "a keyring dialog is up now (gcr-prompter, pid {})",
            pids(&k.prompters)
        );
    }
    match &k.collection {
        Collection::Unlocked => "it is unlocked".to_string(),
        Collection::Locked => "it is locked".to_string(),
        Collection::Missing => "there is none here (no default collection)".to_string(),
        Collection::NotRunning { activatable: true } => {
            "no Secret Service runs (the bus would start gnome-keyring with no unlocked keyring)"
                .to_string()
        }
        Collection::NotRunning { activatable: false } => {
            "nothing provides the Secret Service (install gnome-keyring)".to_string()
        }
        Collection::NoBus => {
            "there is no session bus (run klug from a terminal in your X session)".to_string()
        }
        Collection::Unknown(e) => format!("its state could not be read ({e})"),
    }
}

fn pids(v: &[u32]) -> String {
    v.iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Why an installer for one of `names` must not run now; None when none
/// of them needs the keyring or it is ready (and off Linux).
pub fn blocked(ctx: &Ctx, names: &[String]) -> Option<String> {
    let need: Vec<&str> = names
        .iter()
        .filter(|n| needs(ctx, n))
        .map(String::as_str)
        .collect();
    if need.is_empty() {
        return None;
    }
    let k = state(ctx);
    if ready(&k) {
        return None;
    }
    Some(format!(
        "{} keep{} {} store key in the login keyring, and {}",
        need.join(" "),
        if need.len() == 1 { "s" } else { "" },
        if need.len() == 1 { "its" } else { "their" },
        why(&k)
    ))
}

/// The guard's one message, for a command that stops before running
/// anything.
pub fn refusal(verb: &str, why: &str) -> String {
    format!(
        "klug {verb}: stopped before running any installer: {why}. `./klug keyring` makes or unlocks it (it asks your login password); then run `./klug {verb}` again. Nothing was changed"
    )
}

/// The facts, one per line (what scripts/linux-preflight.sh reports).
pub fn report(ctx: &Ctx, out: &mut dyn Write, k: &Keyring) -> Result<()> {
    let session = session_env(ctx);
    let bus = session
        .iter()
        .find(|(n, _)| n == "DBUS_SESSION_BUS_ADDRESS")
        .map(|(_, v)| v.clone());
    writeln!(
        out,
        "  session bus: {}",
        bus.as_deref()
            .unwrap_or("none (no DBUS_SESSION_BUS_ADDRESS, no <runtime>/bus)")
    )
    .map_err(w)?;
    let service = match (&k.collection, &k.owner) {
        (Collection::NoBus, _) => "not asked (no session bus)".to_string(),
        (Collection::NotRunning { activatable: true }, _) => {
            "nobody provides org.freedesktop.secrets now; the bus starts gnome-keyring on the first request".to_string()
        }
        (Collection::NotRunning { activatable: false }, _) => {
            "nobody provides org.freedesktop.secrets".to_string()
        }
        (_, Some((pid, comm))) => format!("org.freedesktop.secrets is {comm} (pid {pid})"),
        (Collection::Unknown(e), None) => format!("could not ask ({e})"),
        (_, None) => "org.freedesktop.secrets is provided".to_string(),
    };
    writeln!(out, "  secret service: {service}").map_err(w)?;
    let login = match &k.collection {
        Collection::Unlocked => "the default collection is unlocked".to_string(),
        Collection::Locked => "the default collection is locked".to_string(),
        Collection::Missing => "none: no default collection".to_string(),
        Collection::Unknown(e) => format!("could not read it ({e})"),
        _ => "not asked".to_string(),
    };
    writeln!(out, "  login keyring: {login}").map_err(w)?;
    let file = login_file(ctx);
    writeln!(
        out,
        "  keyring file: {} {}",
        tilde(&file, &ctx.home),
        if file.exists() {
            "is there"
        } else {
            "is not there"
        }
    )
    .map_err(w)?;
    writeln!(
        out,
        "  gnome-keyring-daemon: {} running{}",
        k.daemons.len(),
        match k.daemons.len() {
            0 => String::new(),
            1 => format!(" (pid {})", k.daemons[0]),
            _ => format!(
                " (pids {}: all but the session's are strays)",
                pids(&k.daemons)
            ),
        }
    )
    .map_err(w)?;
    if k.prompters.is_empty() {
        writeln!(out, "  keyring dialog: none up").map_err(w)?;
    } else {
        writeln!(
            out,
            "  keyring dialog: UP now (gcr-prompter, pid {}): it holds the keyboard until answered",
            pids(&k.prompters)
        )
        .map_err(w)?;
    }
    Ok(())
}

/// gnome-keyring's Login keyring file.
fn login_file(ctx: &Ctx) -> PathBuf {
    ctx.var("XDG_DATA_HOME")
        .filter(|d| d.starts_with('/'))
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.home.join(".local/share"))
        .join("keyrings/login.keyring")
}

/// `klug keyring [--check]`.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let (fl, names) = crate::flags(rest, &["--check"])?;
    if !names.is_empty() {
        return Err("usage: klug keyring [--check]".to_string());
    }
    let check = !fl.is_empty();
    if ctx.os != "linux" {
        writeln!(
            out,
            "klug keyring: nothing to do on {}: the products' keys are in the login keychain, which login unlocks",
            ctx.os
        )
        .map_err(w)?;
        return Ok(0);
    }
    writeln!(
        out,
        "klug keyring: the login keyring the products keep their store keys in"
    )
    .map_err(w)?;
    let k = state(ctx);
    report(ctx, out, &k)?;
    if ready(&k) {
        writeln!(out, "klug keyring: ready: Login is unlocked; nothing to do").map_err(w)?;
        return Ok(0);
    }
    if check {
        writeln!(
            out,
            "klug keyring: not ready: {}; `./klug keyring` makes or unlocks it",
            why(&k)
        )
        .map_err(w)?;
        return Ok(1);
    }
    Ok(if fix(ctx, out, &k)? { 0 } else { 1 })
}

/// For `setup`/`update`: when the keyring isn't ready, the facts and the
/// fix, inline. True once it is ready.
pub fn ensure(ctx: &Ctx, out: &mut dyn Write) -> Result<bool> {
    let k = state(ctx);
    if ready(&k) {
        writeln!(out, "  login keyring: unlocked").map_err(w)?;
        return Ok(true);
    }
    writeln!(out, "  the login keyring is not ready: {}", why(&k)).map_err(w)?;
    report(ctx, out, &k)?;
    fix(ctx, out, &k)
}

/// [`ensure`], with the login password offered to sudo for Earwig's
/// packet capture when `share` ([`crate::admin::AtStart`]): the line
/// before the prompt says so, the prompt names both, and the password that
/// unlocked Login comes back (None when none was asked or none worked; a
/// wrong one is never given back).
pub fn ensure_sharing(
    ctx: &Ctx,
    out: &mut dyn Write,
    share: bool,
) -> Result<(bool, Option<Zeroizing<String>>)> {
    if !share {
        return Ok((ensure(ctx, out)?, None));
    }
    let k = state(ctx);
    if ready(&k) {
        writeln!(out, "  login keyring: unlocked").map_err(w)?;
        return Ok((true, None));
    }
    writeln!(out, "  the login keyring is not ready: {}", why(&k)).map_err(w)?;
    report(ctx, out, &k)?;
    let mut kept = None;
    let ok = fix_with(ctx, out, &k, Some(&mut kept))?;
    Ok((ok, kept))
}

/// Makes or unlocks Login with the login password. Never asks when it
/// can't help; every wait is bounded. True once it is unlocked.
fn fix(ctx: &Ctx, out: &mut dyn Write, k: &Keyring) -> Result<bool> {
    fix_with(ctx, out, k, None)
}

/// [`fix`]; with `keep`, the prompt is the shared one and the password that
/// unlocked Login is put there.
fn fix_with(
    ctx: &Ctx,
    out: &mut dyn Write,
    k: &Keyring,
    mut keep: Option<&mut Option<Zeroizing<String>>>,
) -> Result<bool> {
    let say = |out: &mut dyn Write, s: &str| writeln!(out, "klug keyring: {s}").map_err(w);
    if !k.prompters.is_empty() {
        say(
            out,
            &format!(
                "a keyring dialog is up (gcr-prompter, pid {}): answer or cancel it, then run `./klug keyring` again. Nothing was changed",
                pids(&k.prompters)
            ),
        )?;
        return Ok(false);
    }
    match &k.collection {
        Collection::Unlocked => return Ok(true),
        Collection::NoBus | Collection::Unknown(_) => {
            say(
                out,
                &format!("can't fix this from here: {}. Nothing was changed", why(k)),
            )?;
            return Ok(false);
        }
        Collection::NotRunning { activatable: false } => {
            say(
                out,
                "nothing provides the Secret Service: install gnome-keyring (Arch: pacman -S gnome-keyring), then run `./klug keyring` again. Nothing was changed",
            )?;
            return Ok(false);
        }
        _ => {}
    }
    if let Some((pid, comm)) = &k.owner
        && comm != "gnome-keyring-d"
    {
        say(
            out,
            &format!(
                "the Secret Service here is {comm} (pid {pid}), not gnome-keyring: unlock its default collection there; klug replaces only gnome-keyring. Nothing was changed"
            ),
        )?;
        return Ok(false);
    }
    let file = login_file(ctx);
    let mut making = !file.exists();
    writeln!(
        out,
        "klug keyring will replace the running gnome-keyring-daemon with one that has your Login keyring {} with your login password,",
        if making { "made" } else { "unlocked" }
    )
    .map_err(w)?;
    writeln!(
        out,
        "so the products can keep their store keys there; where your login runs pam_gnome_keyring, it unlocks Login with the same password at each login."
    )
    .map_err(w)?;
    let mut env = ctx.child_vars();
    env.extend(session_env(ctx));
    let prompt = if keep.is_some() {
        writeln!(out, "  {}", crate::admin::SHARED_LINE).map_err(w)?;
        crate::admin::SHARED_KEYRING_PROMPT
    } else {
        "login password: "
    };
    for attempt in 1..=3 {
        let Some(pw) = ctx.ask_secret(out, prompt) else {
            say(out, "no password given; nothing was changed")?;
            return Ok(false);
        };
        if pw.is_empty() {
            say(
                out,
                "an empty password would leave the keyring unencrypted; nothing was changed",
            )?;
            return Ok(false);
        }
        if making {
            let Some(again) = ctx.ask_secret(out, "login password again: ") else {
                say(out, "no password given; nothing was changed")?;
                return Ok(false);
            };
            if *again != *pw {
                say(out, "the two did not match; nothing was changed")?;
                continue;
            }
        }
        if let Err(e) = ctx.probe.keyring_unlock(pw.as_bytes(), &env) {
            drop(pw);
            let hint = if e.contains("No such file") {
                " (is gnome-keyring installed? Arch: pacman -S gnome-keyring)"
            } else {
                ""
            };
            say(out, &format!("{e}{hint}"))?;
            return Ok(false);
        }
        // The new daemon takes the bus name a moment after it starts.
        let mut now = state(ctx);
        for i in 0..10 {
            if ready(&now) || (i >= 3 && now.collection == Collection::Locked) {
                break;
            }
            ctx.probe.sleep(Duration::from_secs(1));
            now = state(ctx);
        }
        // Kept only when it unlocked Login (a typo never goes on).
        match keep.as_deref_mut() {
            Some(slot) if ready(&now) => *slot = Some(pw),
            _ => drop(pw),
        }
        if ready(&now) {
            say(
                out,
                &format!(
                    "Login is unlocked{}: the products can keep their store keys",
                    now.owner
                        .as_ref()
                        .map(|(p, _)| format!(" (gnome-keyring-daemon, pid {p})"))
                        .unwrap_or_default()
                ),
            )?;
            return Ok(true);
        }
        making = !file.exists();
        match &now.collection {
            Collection::Locked => say(
                out,
                &format!(
                    "that password did not unlock Login: it stays locked{}",
                    if attempt < 3 { "; try again" } else { "" }
                ),
            )?,
            _ => {
                say(
                    out,
                    &format!(
                        "after gnome-keyring-daemon --replace --unlock, {}",
                        why(&now)
                    ),
                )?;
                report(ctx, out, &now)?;
                say(
                    out,
                    "run `./klug keyring` again; if it says the same, `scripts/linux-preflight.sh` shows more",
                )?;
                return Ok(false);
            }
        }
    }
    say(
        out,
        &format!(
            "Login is still locked. It takes the password it was made with: if your login password changed since, use the old one. {} is the keyring (klug never removes it)",
            tilde(&file, &ctx.home)
        ),
    )?;
    Ok(false)
}
