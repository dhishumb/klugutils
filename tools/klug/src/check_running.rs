//! `klug check`'s second question, per product: is what runs the build
//! that is installed? Each product is asked the most reliable read-only
//! way it has (products/*, cited); where there is none, "cannot tell".
//!
//! | product | what runs              | is it the installed build?                         |
//! |---------|------------------------|----------------------------------------------------|
//! | ply     | plyd (~/.local/bin's or| Ply's installer's own list of daemons running an   |
//! |         | Plyterm.app's)         | older build (`~/.local/bin/.plyd.stale-pids`); on   |
//! |         |                        | Linux also `/proc/<pid>/exe` ` (deleted)`. No ply   |
//! |         |                        | command may ask: each makes another build switch.  |
//! | kludge  | the server             | `kludge server status --json` (`server.version`;   |
//! |         |                        | connects only, never starts one); refused by an    |
//! |         |                        | older protocol, its `server.json` by the socket    |
//! | issei   | the TUI                | Linux ` (deleted)`; else it started before klug     |
//! | yoink   | the TUI                | installed the build (they never replace themselves) |
//! | tatami  | tatamid                | `tatami ping` (`pong: tatamid X`; never starts one);|
//! |         |                        | Linux ` (deleted)`. Never its start time: on X11 it |
//! |         |                        | swaps by exec, same pid, same start                |
//! | ermine  | the browser            | `ermine-cli version` (`ermine X (…)`; connects only)|
//! | pluck   | the daemon             | `pluck status` (`version X`; connects only)         |
//! | earwig  | the window, or its     | as Issei and Yoink: it started before klug          |
//! |         | shared proxy           | installed the build (no daemon, nothing to ask)     |

use std::path::{Path, PathBuf};

use crate::Ctx;
use crate::check::{ASK_LIMIT, Checked, Finding, How, Repair, Restart};
use crate::layout;
use crate::manifest::Tenant;
use crate::probe::{DELETED, Running};
use crate::util::{expand, local_day, parse_version, tilde};

/// The installed executables whose processes are the product's (the
/// window's or daemon's), as written and with links resolved.
pub fn installed_exes(ctx: &Ctx, name: &str, t: &Tenant, app_dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = t
        .binaries
        .iter()
        .map(|b| layout::path(ctx, b, app_dir))
        .collect();
    if let Some(d) = &t.daemon {
        v.push(layout::path(ctx, d, app_dir));
    }
    for a in &t.apps {
        v.push(layout::path(ctx, a, app_dir));
    }
    match name {
        // plyd beside ply (scripts/install.sh installs ply, plyd, ply-ai).
        "ply" => {
            if let Some(p) = v.first().cloned() {
                v.push(p.with_file_name("plyd"));
            }
        }
        // Linux: the browser is ~/.local/lib/ermine/ermine, which
        // ~/.local/bin/ermine links to (scripts/install.sh LIB_DIR).
        "ermine" if ctx.os == "linux" => v.push(expand("~/.local/lib/ermine/ermine", &ctx.home)),
        _ => {}
    }
    let real: Vec<PathBuf> = v.iter().filter_map(|p| p.canonicalize().ok()).collect();
    for r in real {
        if !v.contains(&r) {
            v.push(r);
        }
    }
    v
}

/// Whether a process's executable is one of the product's installed ones.
pub fn is_product(ctx: &Ctx, name: &str, t: &Tenant, exe: &str, app_dir: &Path) -> bool {
    installed_exes(ctx, name, t, app_dir)
        .iter()
        .any(|p| runs(exe, p))
}

/// Whether `exe` is `path`, or inside the bundle `path`.
fn runs(exe: &str, path: &Path) -> bool {
    let exe = exe.strip_suffix(DELETED).unwrap_or(exe);
    let p = Path::new(exe);
    p == path || (path.extension().is_some_and(|x| x == "app") && p.starts_with(path))
}

/// The processes running the product's installed executables.
pub fn product_pids(
    ctx: &Ctx,
    name: &str,
    t: &Tenant,
    procs: &[Running],
    app_dir: &Path,
) -> Vec<u32> {
    procs
        .iter()
        .filter(|p| is_product(ctx, name, t, &p.exe, app_dir))
        .map(|p| p.pid)
        .collect()
}

fn pids(v: &[&Running]) -> String {
    v.iter()
        .map(|p| p.pid.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The product's own read-only question, bounded.
fn ask(ctx: &Ctx, prog: &Path, args: &[&str]) -> Option<String> {
    if !prog.exists() {
        return None;
    }
    let mut argv = vec![prog.display().to_string()];
    argv.extend(args.iter().map(|s| s.to_string()));
    let mut env = ctx.child_vars();
    env.extend(crate::install::session_env(ctx));
    ctx.probe.ask_within(&argv, &env, ASK_LIMIT)
}

/// The installed binary called `file` (klug.toml's `binaries`).
fn bin(ctx: &Ctx, t: &Tenant, file: &str, app_dir: &Path) -> Option<PathBuf> {
    t.binaries
        .iter()
        .map(|b| layout::path(ctx, b, app_dir))
        .find(|p| p.file_name().is_some_and(|f| f == file))
}

/// Whether the product's processes run the installed build; findings and
/// "cannot tell"s go into `c`.
pub fn installed_build(
    ctx: &Ctx,
    c: &mut Checked,
    name: &str,
    t: &Tenant,
    procs: &[Running],
    app_dir: &Path,
) {
    let Some(installed) = c.installed.clone() else {
        return;
    };
    let exes = installed_exes(ctx, name, t, app_dir);
    let mine: Vec<&Running> = procs
        .iter()
        .filter(|p| exes.iter().any(|e| runs(&p.exe, e)))
        .collect();
    if mine.is_empty() {
        return;
    }
    let h = &ctx.home;
    // Linux: the kernel says the file it runs was replaced.
    let deleted: Vec<&Running> = mine
        .iter()
        .copied()
        .filter(|p| p.exe.ends_with(DELETED))
        .collect();
    let stale = |what: String, fix: String, repair: Repair| Finding { what, fix, repair };
    let again = "./klug update".to_string();
    match name {
        "ply" => {
            let plyd = exes
                .iter()
                .find(|p| p.file_name().is_some_and(|f| f == "plyd"))
                .cloned();
            let Some(plyd) = plyd else {
                return;
            };
            let listed: Vec<u32> = std::fs::read_to_string(plyd.with_file_name(".plyd.stale-pids"))
                .map(|t| t.lines().filter_map(|l| l.trim().parse().ok()).collect())
                .unwrap_or_default();
            // Every plyd of the product's, wherever it was started from:
            // `~/.local/bin/plyd`, or, from 3.20.0 on macOS, Plyterm.app's
            // own (a window opened from the app starts the plyd beside it).
            let daemons: Vec<&Running> = mine
                .iter()
                .copied()
                .filter(|p| {
                    let exe = p.exe.strip_suffix(DELETED).unwrap_or(&p.exe);
                    Path::new(exe).file_name().is_some_and(|f| f == "plyd")
                })
                .collect();
            let old: Vec<&Running> = daemons
                .iter()
                .copied()
                .filter(|p| listed.contains(&p.pid) || p.exe.ends_with(DELETED))
                .collect();
            if !old.is_empty() {
                c.findings.push(stale(
                    format!(
                        "the running plyd (pid {}) is an older build than the installed {installed} (Ply's installer counts it stale)",
                        pids(&old)
                    ),
                    format!("{again}   (at a terminal outside Ply; answer yes to restart Ply)"),
                    Repair::Restart(Restart {
                        pids: old.iter().map(|p| p.pid).collect(),
                        how: How::Ply,
                    }),
                ));
            }
        }
        "kludge" => {
            let Some(kl) = bin(ctx, t, "kludge", app_dir) else {
                return;
            };
            // `{"server":{"pid":N,"version":"X",…}}`, `{"server":null}` (exit 1).
            let said = ask(ctx, &kl, &["server", "status", "--json"]);
            // An older server refuses the installed client when their
            // protocols differ (kludge 8.11.1's installer leaves it running
            // for this question): then its own server.json, beside the
            // socket, names it, when its pid is a running kludge.
            let server = said
                .as_deref()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s.trim()).ok())
                .and_then(|v| v.get("server").cloned())
                .filter(|s| !s.is_null())
                .or_else(|| kludge_meta(ctx, t, app_dir, &mine));
            let before = c.findings.len();
            match server {
                Some(s) => {
                    let v = s.get("version").and_then(|v| v.as_str()).map(str::to_string);
                    let pid = s.get("pid").and_then(|p| p.as_u64()).map(|p| p as u32);
                    match v {
                        Some(v) if v != installed => c.findings.push(stale(
                            format!(
                                "the running kludge server (pid {}) is {v}; {installed} is installed",
                                pid.map(|p| p.to_string()).unwrap_or_else(|| "?".into())
                            ),
                            format!("{} server restart", tilde(&kl, h)),
                            Repair::Restart(Restart {
                                pids: pid.into_iter().collect(),
                                how: How::Command(vec![
                                    kl.display().to_string(),
                                    "server".into(),
                                    "restart".into(),
                                ]),
                            }),
                        )),
                        Some(_) => {}
                        None => c.unknown.push(format!(
                            "whether the running kludge is {installed}: its status names no version"
                        )),
                    }
                }
                None if !deleted.is_empty() => {}
                None => c.unknown.push(format!(
                    "whether the running kludge (pid {}) is {installed}: `kludge server status` gave no answer within {}s",
                    pids(&mine),
                    ASK_LIMIT.as_secs()
                )),
            }
            // Linux's `(deleted)` only when the server's own answer found
            // nothing: a stale server is one finding, with its restart.
            if c.findings.len() == before {
                deleted_finding(ctx, c, name, &deleted, &installed);
            }
        }
        "tatami" => {
            let Some(cli) = bin(ctx, t, "tatami", app_dir) else {
                return;
            };
            // `pong: tatamid X, Accessibility …` (tatami-core reactor/commands.rs).
            let said = ask(ctx, &cli, &["ping"]);
            let running = said.as_deref().and_then(|s| {
                let rest = &s[s.find("pong: tatamid ")? + 14..];
                parse_version(rest.split([',', ' ']).next()?)
            });
            let linux = ctx.os == "linux";
            let swap = |c: &mut Checked, what: String| {
                c.findings.push(stale(
                    what,
                    if linux {
                        format!("{again}   (its installer switches tatamid in place)")
                    } else {
                        format!(
                            "launchctl kickstart -k {}/com.vgupta.tatami",
                            crate::probe::gui_domain()
                        )
                    },
                    if linux {
                        // The X session itself: only ever its in-place swap.
                        Repair::Swap
                    } else {
                        match t.agents.first() {
                            Some(label) => Repair::Restart(Restart {
                                pids: mine.iter().map(|p| p.pid).collect(),
                                how: How::Launchd(label.clone()),
                            }),
                            None => Repair::None,
                        }
                    },
                ))
            };
            match running {
                Some(v) if v != installed => swap(
                    c,
                    format!(
                        "the running tatamid (pid {}) is {v}; {installed} is installed",
                        pids(&mine)
                    ),
                ),
                Some(_) => {}
                None if !deleted.is_empty() => swap(
                    c,
                    format!(
                        "the running tatamid (pid {}) runs a build that was replaced since it started; {installed} is installed",
                        pids(&deleted)
                    ),
                ),
                None => c.unknown.push(format!(
                    "whether the running tatamid (pid {}) is {installed}: `tatami ping` gave no answer within {}s",
                    pids(&mine),
                    ASK_LIMIT.as_secs()
                )),
            }
        }
        "ermine" => {
            let Some(cli) = bin(ctx, t, "ermine-cli", app_dir) else {
                return;
            };
            // `ermine X (chromium Y, protocol N); ermine-cli Z` (ermine-cli main.rs).
            let said = ask(ctx, &cli, &["version"]);
            let running = said.as_deref().and_then(|s| {
                let rest = &s[s.find("ermine ")? + 7..];
                parse_version(rest.split_whitespace().next()?)
            });
            // What its installer starts again (`start_ermine`): the
            // executable itself, by path.
            let exe = exes
                .iter()
                .find(|p| p.extension().is_some_and(|x| x == "app"))
                .map(|a| a.join("Contents/MacOS/ermine"))
                .or_else(|| (ctx.os == "linux").then(|| expand("~/.local/lib/ermine/ermine", h)));
            let restart = |pids: Vec<u32>| match &exe {
                Some(exe) => Repair::Restart(Restart {
                    pids,
                    how: How::Ermine {
                        cli: cli.clone(),
                        dir: None,
                        reopen: exe.clone(),
                        save: true,
                    },
                }),
                None => Repair::None,
            };
            match running {
                Some(v) if v != installed => c.findings.push(stale(
                    format!("the running Ermine is {v}; {installed} is installed"),
                    format!(
                        "{} ':session-save --force _upgrade', quit Ermine, open it again and `:session-load --delete _upgrade`",
                        tilde(&cli, h)
                    ),
                    restart(mine.iter().map(|p| p.pid).collect()),
                )),
                Some(_) => {}
                None if !deleted.is_empty() => c.findings.push(stale(
                    format!(
                        "the running Ermine (pid {}) runs a build that was replaced since it started; {installed} is installed",
                        pids(&deleted)
                    ),
                    "quit Ermine and open it again".to_string(),
                    restart(mine.iter().map(|p| p.pid).collect()),
                )),
                None => c.unknown.push(format!(
                    "whether the running Ermine (pid {}) is {installed}: `ermine-cli version` gave no answer within {}s",
                    pids(&mine),
                    ASK_LIMIT.as_secs()
                )),
            }
        }
        "pluck" => {
            let Some(cli) = bin(ctx, t, "pluck", app_dir) else {
                return;
            };
            // `running` / `pid N` / … / `version X` (pluck cli.rs).
            let said = ask(ctx, &cli, &["status"]);
            let running = said.as_deref().and_then(|s| {
                s.lines()
                    .map(str::trim)
                    .find_map(|l| l.strip_prefix("version "))
                    .and_then(parse_version)
            });
            let how = if ctx.os == "macos" {
                t.agents.first().cloned().map(How::Launchd)
            } else {
                Some(How::Command(vec![
                    cli.display().to_string(),
                    "daemon".into(),
                    "restart".into(),
                ]))
            };
            let repair = |pids: Vec<u32>| match &how {
                Some(how) => Repair::Restart(Restart {
                    pids,
                    how: how.clone(),
                }),
                None => Repair::None,
            };
            let fix = format!("{} daemon restart", tilde(&cli, h));
            match running {
                Some(v) if v != installed => c.findings.push(stale(
                    format!(
                        "the running pluck (pid {}) is {v}; {installed} is installed",
                        pids(&mine)
                    ),
                    fix,
                    repair(mine.iter().map(|p| p.pid).collect()),
                )),
                Some(_) => {}
                None if !deleted.is_empty() => c.findings.push(stale(
                    format!(
                        "the running pluck (pid {}) runs a build that was replaced since it started; {installed} is installed",
                        pids(&deleted)
                    ),
                    fix,
                    repair(mine.iter().map(|p| p.pid).collect()),
                )),
                None => c.unknown.push(format!(
                    "whether the running pluck (pid {}) is {installed}: `pluck status` gave no answer within {}s",
                    pids(&mine),
                    ASK_LIMIT.as_secs()
                )),
            }
        }
        // Issei and Yoink: a TUI in someone's terminal, no daemon and no
        // way to ask it; they never replace themselves, so one started
        // before klug installed the build runs the one before. Earwig the
        // same: its window, or its shared proxy (`earwig proxy on`).
        _ => {
            if !deleted.is_empty() {
                deleted_finding(ctx, c, name, &deleted, &installed);
                return;
            }
            let since = c.installed_at;
            match since {
                Some(at) => {
                    let older: Vec<&Running> = mine
                        .iter()
                        .copied()
                        .filter(|p| p.started > 0 && p.started < at)
                        .collect();
                    if !older.is_empty() {
                        c.findings.push(stale(
                            format!(
                                "{name} (pid {}) was started before {installed} was installed on {}, so it runs the build before",
                                pids(&older),
                                local_day(at)
                            ),
                            format!("quit {name} (pid {}) and start it again", pids(&older)),
                            Repair::None,
                        ));
                    }
                }
                None => c.unknown.push(format!(
                    "whether the running {name} (pid {}) is {installed}: klug has no record of when it was installed",
                    pids(&mine)
                )),
            }
        }
    }
}

/// Linux's `(deleted)` for a product with nothing better to say.
fn deleted_finding(ctx: &Ctx, c: &mut Checked, name: &str, deleted: &[&Running], installed: &str) {
    if deleted.is_empty() || c.findings.iter().any(|f| f.what.contains("replaced")) {
        return;
    }
    let _ = ctx;
    c.findings.push(Finding {
        what: format!(
            "{name} (pid {}) runs a build that was replaced since it started; {installed} is installed",
            pids(deleted)
        ),
        fix: format!("quit {name} (pid {}) and start it again", pids(deleted)),
        repair: Repair::None,
    });
}

/// The running kludge server as its `server.json` names it
/// (`{"pid":N,"version":"X","protocol":P}`, beside the socket:
/// products/kludge crates/kludge-core paths.rs `server_meta_path`), in
/// `kludge server status --json`'s `server` shape; only when that pid is
/// one of `mine` (a file left by a crash names nothing). Read-only.
fn kludge_meta(
    ctx: &Ctx,
    t: &Tenant,
    app_dir: &Path,
    mine: &[&Running],
) -> Option<serde_json::Value> {
    t.sockets.iter().find_map(|s| {
        let sock = layout::path_here(ctx, s, app_dir)?;
        let text = std::fs::read_to_string(sock.with_file_name("server.json")).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let pid = v.get("pid")?.as_u64()?;
        let version = v.get("version")?.as_str()?;
        mine.iter()
            .any(|p| u64::from(p.pid) == pid)
            .then(|| serde_json::json!({ "pid": pid, "version": version }))
    })
}

/// Ermine's process holding the Chromium profile in `dir`: its
/// SingletonLock is a link to `<host>-<pid>` (scripts/install.sh
/// `profile_pid`). Read-only.
pub fn ermine_holder(dir: &Path) -> Option<u32> {
    for lock in ["cache/cef/default/SingletonLock", "cache/cef/SingletonLock"] {
        if let Ok(target) = std::fs::read_link(dir.join(lock)) {
            let t = target.to_string_lossy();
            return t.rsplit('-').next()?.parse().ok();
        }
    }
    None
}
