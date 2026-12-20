//! `klug doctor [--login [--after <s>]]`, and the LaunchAgent that runs it
//! at login: `--install-agent`, `--remove-agent`, `--agent-plist`
//! (docs/plans/grant-once.md, design 5).
//!
//! What breaks at a restart is checked at login: each `privacy` product's
//! grant, every agent klug.toml names started by launchd, no Ply session
//! shown in more than one window, no product logging errors since boot.
//! `--login` raises one notification per problem, naming the product and
//! the fix, and writes it to `<root>/logs/login.log`; it is quiet when all
//! is well. Every touch of the system goes through the probe.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::Ctx;
use crate::layout;
use crate::manifest::Manifest;
use crate::privacy::{self, State};
use crate::probe::gui_domain;
use crate::util::{Result, expand, iso_utc, local_stamp, now_secs, private_dir, tilde, timestamp};

/// The LaunchAgent's label.
pub const LABEL: &str = "dev.dhishumb.klug.login";
/// How long after login the agent waits before it checks.
pub const DELAY: u64 = 60;

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// Something wrong, for one product, with the fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub tenant: String,
    pub what: String,
    pub fix: String,
}

impl Problem {
    fn new(tenant: &str, what: String, fix: String) -> Problem {
        Problem {
            tenant: tenant.to_string(),
            what,
            fix,
        }
    }

    pub fn line(&self) -> String {
        format!("{}: {}; fix: {}", self.tenant, self.what, self.fix)
    }
}

/// What the checks found: problems, and what they could not check.
#[derive(Debug, Default)]
pub struct Report {
    pub problems: Vec<Problem>,
    pub notes: Vec<String>,
}

/// Runs every check.
pub fn check(ctx: &Ctx, m: &Manifest) -> Result<Report> {
    let mut r = Report::default();
    let mac = ctx.os == "macos" && !layout::scratch(ctx);
    let mut reported: Vec<String> = Vec::new();
    if mac {
        for row in privacy::rows(ctx, m, &[])? {
            let t = &row.tenant;
            let fix = format!("klug privacy fix {t}");
            let what = match row.state {
                State::Trusted | State::NotInstalled => continue,
                State::Unknown => {
                    r.notes.push(format!(
                        "{t}: can't tell whether Accessibility is granted ({})",
                        row.note.as_deref().unwrap_or("no answer")
                    ));
                    continue;
                }
                State::Untrusted => "Accessibility NOT granted".to_string(),
                State::OutsideLaunchd => {
                    "runs outside launchd, so macOS checks the grant of whatever started it"
                        .to_string()
                }
                State::NotRunning => "its daemon is not running".to_string(),
            };
            r.problems.push(Problem::new(t, what, fix));
            reported.push(t.clone());
        }
        // Every agent klug.toml names, where its plist is installed.
        for n in m.names() {
            if reported.contains(&n) {
                continue;
            }
            for label in &m.get(&n)?.agents {
                let plist = agent_plist(ctx, label);
                if !plist.exists() {
                    continue;
                }
                match ctx.probe.launchd_job(label) {
                    None => r.problems.push(Problem::new(
                        &n,
                        format!("launchd has not loaded {label}"),
                        format!(
                            "launchctl bootstrap {} {}",
                            gui_domain(),
                            tilde(&plist, &ctx.home)
                        ),
                    )),
                    Some(j) if !j.running => r.problems.push(Problem::new(
                        &n,
                        format!("{label} is not running"),
                        format!("launchctl kickstart {}/{label}", gui_domain()),
                    )),
                    Some(_) => {}
                }
            }
        }
    }
    // Earwig: packet capture (macOS and Linux). Off is a choice and
    // login-needed a wait (a note); set up but broken or older is what a
    // restart shows (a problem).
    let linux = ctx.os == "linux" && !layout::scratch(ctx);
    if (mac || linux)
        && let Some(c) = crate::admin::capture(ctx, m)
    {
        use crate::admin::Capture;
        let t = crate::admin::TENANT;
        match &c {
            Capture::On => {}
            Capture::Off | Capture::NeedsLogin | Capture::Unknown(_) => {
                r.notes.push(format!("{t}: {}", c.line()))
            }
            Capture::Older | Capture::Partial(_) => {
                r.problems
                    .push(Problem::new(t, c.what(), "./klug admin earwig".to_string()))
            }
        }
    }
    // Ply: a session shown in two windows is the same shells twice.
    if let Some(ply) = m
        .tenant
        .get("ply")
        .and_then(|t| t.binaries.first())
        .map(|b| expand(b, &ctx.home))
        .filter(|p| p.exists())
    {
        match ctx.probe.ply_sessions(&ply, &ctx.env) {
            Some(sessions) => {
                for (name, n) in sessions.into_iter().filter(|(_, n)| *n > 1) {
                    r.problems.push(Problem::new(
                        "ply",
                        format!("session {name} is open in {n} windows (the same shells in each)"),
                        "close all but one of its Plyterm windows".to_string(),
                    ));
                }
            }
            None => r
                .notes
                .push("ply: `ply ls --json` gave no answer".to_string()),
        }
    }
    // Errors each product logged since boot.
    match ctx.probe.boot_time() {
        Some(boot) => {
            let (utc, local) = (iso_utc(boot), local_stamp(boot));
            let reg = crate::registry::Registry::open_read(&ctx.klug_home)?;
            let (app_dir, _) = layout::app_dir(ctx, m, &reg);
            for n in m.names() {
                for l in &m.get(&n)?.logs {
                    let p = layout::path(ctx, l, &app_dir);
                    let Ok(text) = std::fs::read_to_string(&p) else {
                        continue;
                    };
                    let (count, last) = errors_since(&text, &utc, &local);
                    if count > 0 {
                        r.problems.push(Problem::new(
                            &n,
                            format!(
                                "{count} error{} in its log since boot; the last: {}",
                                if count == 1 { "" } else { "s" },
                                last.unwrap_or_default()
                            ),
                            format!("read {}", tilde(&p, &ctx.home)),
                        ));
                    }
                }
            }
        }
        None => {
            if mac {
                r.notes
                    .push("logs: when this Mac booted is not known; not read".to_string());
            }
        }
    }
    Ok(r)
}

/// A log's error lines written at or after boot: (count, the last one).
/// A line starts with its time, `2026-11-25T04:09:42…Z` (UTC, tracing) or
/// `2026-11-24 23:09:42…` (local, Pluck); it is an error when a word among
/// its first four is `ERROR` or `ERROR:`, or its message starts with
/// `error`. Lines without a time are skipped.
pub fn errors_since(text: &str, boot_utc: &str, boot_local: &str) -> (usize, Option<String>) {
    let mut count = 0;
    let mut last = None;
    for line in text.lines() {
        let b = line.as_bytes();
        if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
            continue;
        }
        let since = match b[10] {
            b'T' => boot_utc,
            b' ' => boot_local,
            _ => continue,
        };
        if &line[..19] < since {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().take(4).collect();
        let level = words.iter().any(|w| *w == "ERROR" || *w == "ERROR:");
        let msg = words
            .get(if b[10] == b'T' { 1 } else { 3 })
            .is_some_and(|w| w.to_ascii_lowercase().starts_with("error"));
        if level || msg {
            count += 1;
            last = Some(line.chars().take(200).collect::<String>());
        }
    }
    (count, last)
}

/// `~/Library/LaunchAgents/<label>.plist`.
pub fn agent_plist(ctx: &Ctx, label: &str) -> PathBuf {
    ctx.home
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist"))
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The login agent's plist: `/bin/sh <repo>/klug doctor --login --after
/// 60` at load (each login), through the ./klug shim so it runs this
/// checkout's klug (built when stale; cargo is on its PATH). KLUG_HOME is
/// set only for a root other than ~/.klugutils: set, it would make every
/// product's command treat its real folder as a scratch one.
pub fn plist_text(ctx: &Ctx) -> String {
    let home = ctx.home.display().to_string();
    let logs = ctx.klug_home.join("logs").join("login-agent.log");
    let mut env = format!(
        "\t\t<key>PATH</key>\n\t\t<string>{}</string>\n",
        xml(&format!(
            "{home}/.cargo/bin:{home}/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        ))
    );
    if ctx.klug_home != ctx.home.join(".klugutils") {
        env.push_str(&format!(
            "\t\t<key>KLUG_HOME</key>\n\t\t<string>{}</string>\n",
            xml(&ctx.klug_home.display().to_string())
        ));
    }
    let args: Vec<String> = [
        "/bin/sh".to_string(),
        ctx.repo.join("klug").display().to_string(),
        "doctor".to_string(),
        "--login".to_string(),
        "--after".to_string(),
        DELAY.to_string(),
    ]
    .iter()
    .map(|a| format!("\t\t<string>{}</string>\n", xml(a)))
    .collect();
    let logs = xml(&logs.display().to_string());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>{LABEL}</string>
\t<key>ProgramArguments</key>
\t<array>
{}\t</array>
\t<key>EnvironmentVariables</key>
\t<dict>
{env}\t</dict>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>ProcessType</key>
\t<string>Background</string>
\t<key>StandardOutPath</key>
\t<string>{logs}</string>
\t<key>StandardErrorPath</key>
\t<string>{logs}</string>
</dict>
</plist>
",
        args.concat()
    )
}

/// `klug doctor …`.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let usage = "usage: klug doctor [--login [--after <seconds>]] | --install-agent | --remove-agent | --agent-plist";
    let first = rest.first().map(String::as_str);
    match first {
        Some("--install-agent") if rest.len() == 1 => return install_agent(ctx, out),
        Some("--remove-agent") if rest.len() == 1 => return remove_agent(ctx, out),
        Some("--agent-plist") if rest.len() == 1 => {
            write!(out, "{}", plist_text(ctx)).map_err(w)?;
            return Ok(0);
        }
        _ => {}
    }
    let mut login = false;
    let mut after = 0u64;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--login" => login = true,
            "--after" => {
                after = it
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| usage.to_string())?;
            }
            _ => return Err(usage.to_string()),
        }
    }
    if after > 0 {
        ctx.probe.sleep(Duration::from_secs(after));
    }
    let m = Manifest::load(&ctx.repo)?;
    let report = check(ctx, &m)?;
    if login {
        login_report(ctx, out, &report)
    } else {
        for p in &report.problems {
            writeln!(out, "{}", p.line()).map_err(w)?;
        }
        for n in &report.notes {
            writeln!(out, "note: {n}").map_err(w)?;
        }
        if report.problems.is_empty() {
            writeln!(out, "klug doctor: all well").map_err(w)?;
        }
        Ok(if report.problems.is_empty() { 0 } else { 1 })
    }
}

/// `--login`: one notification per problem, each line in login.log;
/// nothing shown when all is well (login.log says it ran).
fn login_report(ctx: &Ctx, out: &mut dyn Write, report: &Report) -> Result<i32> {
    let mut lines: Vec<String> = Vec::new();
    for p in &report.problems {
        let shown = format!("{}. Fix: {}", p.what, p.fix);
        let sent = ctx.probe.notify(&format!("klug: {}", p.tenant), &shown);
        writeln!(out, "{}", p.line()).map_err(w)?;
        lines.push(match sent {
            Ok(()) => p.line(),
            Err(e) => format!("{} (no notification: {e})", p.line()),
        });
    }
    for n in &report.notes {
        lines.push(format!("note: {n}"));
    }
    if report.problems.is_empty() {
        lines.push("all well".to_string());
    }
    let log = ctx.klug_home.join("logs").join("login.log");
    append(&log, &timestamp(now_secs()), &lines)?;
    Ok(if report.problems.is_empty() { 0 } else { 1 })
}

fn append(log: &Path, stamp: &str, lines: &[String]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = log.parent() {
        private_dir(d)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log)
        .map_err(|e| format!("open {}: {e}", log.display()))?;
    for l in lines {
        writeln!(f, "{stamp} {l}").map_err(w)?;
    }
    Ok(())
}

/// Why the agent can't be installed or removed here, if so.
fn agent_refused(ctx: &Ctx) -> Option<String> {
    if ctx.os != "macos" {
        return Some(format!(
            "the login agent is a macOS LaunchAgent; not on {}",
            ctx.os
        ));
    }
    if layout::scratch(ctx) {
        return Some("KLUG_SCRATCH=1: no LaunchAgent is installed or removed".to_string());
    }
    None
}

/// `--install-agent`: writes the plist and loads it (it runs once now,
/// then at each login).
fn install_agent(ctx: &Ctx, out: &mut dyn Write) -> Result<i32> {
    if let Some(why) = agent_refused(ctx) {
        writeln!(out, "klug doctor: {why}").map_err(w)?;
        return Ok(1);
    }
    let plist = agent_plist(ctx, LABEL);
    if let Some(d) = plist.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
    }
    private_dir(&ctx.klug_home.join("logs"))?;
    std::fs::write(&plist, plist_text(ctx))
        .map_err(|e| format!("write {}: {e}", plist.display()))?;
    crate::util::set_mode(&plist, 0o644)?;
    if ctx.probe.launchd_job(LABEL).is_some() {
        ctx.probe.launchd_unload(LABEL)?;
    }
    ctx.probe.launchd_load(&plist)?;
    writeln!(
        out,
        "klug doctor: installed {}: `klug doctor --login` runs {DELAY} s after each login (and once now); problems are notified and written to {}",
        tilde(&plist, &ctx.home),
        tilde(&ctx.klug_home.join("logs").join("login.log"), &ctx.home)
    )
    .map_err(w)?;
    Ok(0)
}

/// `--remove-agent`: unloads it and removes the plist.
fn remove_agent(ctx: &Ctx, out: &mut dyn Write) -> Result<i32> {
    if let Some(why) = agent_refused(ctx) {
        writeln!(out, "klug doctor: {why}").map_err(w)?;
        return Ok(1);
    }
    let plist = agent_plist(ctx, LABEL);
    if ctx.probe.launchd_job(LABEL).is_some() {
        ctx.probe.launchd_unload(LABEL)?;
    }
    let had = plist.exists();
    if had {
        std::fs::remove_file(&plist).map_err(|e| format!("remove {}: {e}", plist.display()))?;
    }
    writeln!(
        out,
        "klug doctor: {}",
        if had {
            format!("removed {}", tilde(&plist, &ctx.home))
        } else {
            "the login agent was not installed".to_string()
        }
    )
    .map_err(w)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_since_boot_in_both_formats() {
        let text = "\
2026-11-25T04:00:00.1Z ERROR tatamid: before boot
2026-11-25T04:31:02.758822Z  INFO key tap installed
2026-11-25T04:32:02.5Z  WARN app errors on every frame write
2026-11-25T04:33:00.1Z ERROR tatamid: socket taken
2026-11-24 22:00:00.000 pluck: error: before boot
2026-11-24 23:12:44.097 pluck: accessibility not trusted
2026-11-24 23:13:00.000 pluck: error reading items.json
no time on this line ERROR
";
        let (n, last) = errors_since(text, "2026-11-25T04:09:42", "2026-11-24 23:09:42");
        assert_eq!(n, 2);
        assert_eq!(
            last.as_deref(),
            Some("2026-11-24 23:13:00.000 pluck: error reading items.json")
        );
        assert_eq!(errors_since("", "x", "y"), (0, None));
    }

    #[test]
    fn xml_is_escaped() {
        assert_eq!(xml("a&b<c>\"d"), "a&amp;b&lt;c&gt;&quot;d");
    }
}
