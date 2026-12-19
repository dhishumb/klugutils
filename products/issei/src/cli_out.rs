//! What the CLI prints for a program (Pluck's launcher drives issei this
//! way, as it drives kludge): kludge's contract, copied. Data goes to
//! stdout, messages to stderr; `--json` prints one JSON value with
//! stable field names instead of the text; exit 0 is success, 1 the
//! thing failed (not found, lint errors, an app that died), 2 a usage
//! error (clap's, and [`usage`] for one clap cannot see). Secrets are
//! masked here unless the verb was told to reveal them, with
//! [`MASK`] like the store tab.
//!
//! `issei launch --json` is the exception to one value: it is a stream,
//! one event object per line ([`run_event_json`]), since the run goes on
//! until it is stopped.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{
    db::Db,
    launch::{RunEvent, Stream, preflight},
    lint::{Finding, Severity},
    model::{App, EnvName, Profile, Project, Story},
    work::doctor::{Report, Verdict},
};

pub use crate::db::browse::MASK;

/// Print `v` pretty, with a trailing newline.
pub fn print_json(v: &Value) {
    use std::io::Write;
    // A reader that went away (EPIPE) is not worth a panic.
    let _ = writeln!(
        std::io::stdout().lock(),
        "{}",
        serde_json::to_string_pretty(v).unwrap_or_default()
    );
}

/// A usage error clap cannot see (a value that must come on a pipe):
/// the message on stderr, exit 2.
pub fn usage(msg: &str) -> ! {
    eprintln!("issei: {msg}");
    std::process::exit(2)
}

/// A project with its apps; each app's port per env (the port key's
/// value there, else the default port).
pub fn project_json(db: &Db, p: &Project) -> Value {
    let cfg = crate::config::Config::load(db).unwrap_or_default();
    let setting = cfg.env_policy_value();
    json!({
        "slug": p.slug,
        "name": p.name,
        "root": p.root,
        "added_at": p.added_at,
        // 6.0.0: the project's real env names in the one env order (a
        // gitops project's store environments, else the four envs);
        // `issei launch --env` takes each.
        "envs": crate::projenv::project_env_names(db, &cfg, p),
        "apps": p.apps.iter().map(|a| {
            let mut v = app_json(db, a, setting);
            // 6.1.0: the command that syncs the app's dependencies, from
            // the files in its folder (`detect::deps`), or null. Issei
            // runs nothing: a caller (Pluck) runs `argv` in `cwd`.
            v["sync"] = sync_json(
                crate::detect::deps::sync_of(&p.root, a, cfg.launch_path_value().as_deref())
                    .as_ref(),
            );
            // 7.4.0: the Rust extension (pyo3 / maturin) the app's
            // Python loads, read from its venv and folders under its
            // *native debug* setting, or null (`launch::native`).
            v["native"] = native_json(crate::launch::native::of_app(a, &p.root).as_ref());
            v
        }).collect::<Vec<_>>(),
        // 7.1.0: the make targets of the project's root Makefile
        // (`detect::make`, read statically, never by running make), or
        // null. Issei runs nothing: a caller (Pluck) runs `make <name>`
        // in `cwd`.
        "make": make_json(crate::detect::make::read(&p.root).as_ref()),
    })
}

/// `{"file","cwd","targets":[{"name","desc","phony"}]}` of a project's
/// root Makefile, or null. `targets` is empty for a file too big or not
/// UTF-8 (a Makefile all the same).
pub fn make_json(m: Option<&crate::detect::make::Makefile>) -> Value {
    match m {
        Some(m) => json!({
            "file": m.file,
            "cwd": m.cwd,
            "targets": m.targets.iter().map(|t| json!({
                "name": t.name,
                "desc": t.desc,
                "phony": t.phony,
            })).collect::<Vec<_>>(),
        }),
        None => Value::Null,
    }
}

/// `{"crates","modules","symbols","by"}` of an app's Rust extension, or
/// null.
pub fn native_json(n: Option<&crate::launch::native::Native>) -> Value {
    n.map(crate::launch::native::Native::json)
        .unwrap_or(Value::Null)
}

/// `{"tool","argv","cwd","by"}` of an app's sync command, or null.
pub fn sync_json(s: Option<&crate::detect::deps::Sync>) -> Value {
    match s {
        Some(s) => json!({
            "tool": s.tool,
            "argv": s.argv,
            "cwd": s.cwd,
            "by": s.by,
        }),
        None => Value::Null,
    }
}

fn app_json(db: &Db, a: &App, setting: crate::model::EnvPolicy) -> Value {
    let mut ports: BTreeMap<&str, Value> = BTreeMap::new();
    for env in EnvName::ALL {
        let from_store = match (&a.port_key, a.id) {
            (Some(k), Some(id)) => db
                .env_get(id, env, k)
                .ok()
                .flatten()
                .map(|v| v.value.trim().to_string())
                .filter(|v| !v.is_empty()),
            _ => None,
        };
        let port = match from_store {
            Some(v) => v.parse::<u16>().map(Value::from).unwrap_or(Value::from(v)),
            None => a.default_port.map(Value::from).unwrap_or(Value::Null),
        };
        ports.insert(env.as_str(), port);
    }
    json!({
        "id": a.app_id,
        "name": a.name,
        "dir": a.dir,
        "kind": a.kind.to_string(),
        "role": a.role.to_string(),
        "enabled": a.enabled,
        "env_target": a.env_target,
        "sample": a.sample,
        "port_key": a.port_key,
        "default_port": a.default_port,
        "ports": ports,
        "run": a.run,
        "test": a.test,
        "debug": a.debug,
        "debug_pre": a.debug_pre,
        "debug_kind": a.debug_kind.to_string(),
        "debug_program": a.debug_program,
        "required_keys": a.required_keys,
        "env_policy": a.env_policy.map(|p| p.to_string()),
        "env_policy_effective": a.env_policy.unwrap_or(setting).to_string(),
        "venv": a.venv.to_string(),
        "venv_activate": a.venv_activate,
        // 6.0.0: the launch configuration whose debug setup it took.
        "debug_from": a.debug_from,
        // 7.4.0: `auto`, `on` or `off`.
        "native_debug": a.native_debug.as_str(),
    })
}

pub fn profile_json(p: &Profile) -> Value {
    json!({
        "name": p.name,
        "env": p.env_name(),
        "mode": p.mode.to_string(),
        "apps": p.apps.iter().map(|(s, a)| json!({"project": s, "app": a})).collect::<Vec<_>>(),
        "created_at": p.created_at,
        "default": p.default,
    })
}

/// A story; `transcript` is how many turns it has (`show` counts them,
/// `list` does not), and `show` adds the text and the notes.
pub fn story_json(s: &Story, transcript: Option<usize>, full: bool) -> Value {
    let mut v = json!({
        "key": s.key,
        "summary": s.summary,
        "state": s.state.as_str(),
        "source": s.source.as_str(),
        "url": s.url,
        "status": s.status,
        "issue_type": s.issue_type,
        "fetched_at": s.fetched_at,
        "created_at": s.created_at,
        "repos": s.repos.iter().map(|r| json!({
            "project": r.slug,
            "root": r.root,
            "branch": r.branch,
        })).collect::<Vec<_>>(),
    });
    if let Some(n) = transcript {
        v["transcript_lines"] = json!(n);
    }
    if full {
        v["description"] = json!(s.description);
        v["notes"] = json!(s.notes);
    }
    v
}

/// One row of `issei story find --json`. `stored`: the store has a
/// story with this key.
pub fn find_row_json(f: &crate::work::find::Found, stored: bool) -> Value {
    json!({
        "key": f.key,
        "summary": f.summary,
        "status": f.status,
        "type": f.issue_type,
        "assignee": f.assignee,
        "updated": f.updated,
        "url": f.url,
        "stored": stored,
    })
}

/// One row of `issei env show`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EnvRow {
    pub app: String,
    pub env: &'static str,
    pub key: String,
    /// [`MASK`] when `masked`.
    pub value: String,
    /// The store's secret flag (set by the key's name at import, or by
    /// hand in the grid / `env set --secret`).
    pub secret: bool,
    /// Whether `value` is the mask: `secret` and not revealed.
    pub masked: bool,
}

/// The vars of `p`'s apps (`app` narrows to one, `env` to one env),
/// secrets masked unless `reveal`.
pub fn env_rows(
    db: &Db,
    p: &Project,
    app: Option<&str>,
    env: Option<EnvName>,
    reveal: bool,
) -> anyhow::Result<Vec<EnvRow>> {
    let mut out = Vec::new();
    for a in p
        .apps
        .iter()
        .filter(|a| app.is_none_or(|id| a.app_id == id))
    {
        let Some(id) = a.id else { continue };
        for e in EnvName::ALL
            .into_iter()
            .filter(|e| env.is_none_or(|x| x == *e))
        {
            for v in db.env_list(id, e)? {
                let masked = v.secret && !reveal;
                out.push(EnvRow {
                    app: a.app_id.clone(),
                    env: e.as_str(),
                    key: v.key,
                    value: if masked { MASK.to_string() } else { v.value },
                    secret: v.secret,
                    masked,
                });
            }
        }
    }
    Ok(out)
}

pub fn finding_json(f: &Finding) -> Value {
    json!({
        "severity": match f.severity { Severity::Error => "error", Severity::Warn => "warn" },
        "kind": f.kind,
        "label": f.kind.label(),
        "project": f.project,
        "app": f.app_id,
        "env": f.env.map(EnvName::as_str),
        "key": f.key,
        "detail": f.detail,
    })
}

pub fn doctor_json(r: &Report, v: &Verdict, applied: bool) -> Value {
    let verdict = match v {
        Verdict::Keep(why) => {
            json!({"action": "keep", "to": Value::Null, "why": why, "applied": false})
        }
        Verdict::Set(to, why) => json!({"action": "set", "to": to, "why": why, "applied": applied}),
    };
    json!({
        "servers": r.servers.iter().map(|s| json!({
            "name": s.name,
            "url": s.url,
            "ok": s.models.is_ok(),
            "models": s.models.as_ref().ok(),
            "error": s.models.as_ref().err(),
        })).collect::<Vec<_>>(),
        "acp": {"command": r.acp, "path": r.acp_path},
        "kludge": r.kludge.as_ref().map(|k| {
            use crate::work::kludge_cli::Source;
            let (via, command) = match &k.source {
                Source::Cli { binary, .. } => ("cli", Some(binary.clone())),
                Source::File(_) => ("file", None),
                Source::Encrypted(_) => ("encrypted", None),
                Source::None => ("none", None),
            };
            json!({
                "path": k.source.store(),
                "repos": k.repos.as_ref().ok(),
                "via": via,
                "command": command,
                "error": k.repos.as_ref().err(),
            })
        }),
        "agent": r.agent,
        "verdict": verdict,
    })
}

/// The shared recovery shape (every dhishumb product prints this one).
pub fn recovery_json(st: &crate::db::recovery::Status) -> Value {
    json!({
        "recovery": st.recovery.as_str(),
        "recipient": st.recipient,
        "sealed_to": st.sealed_to,
        "blob": st.blob,
    })
}

/// `doctor --json`'s `store`: how the store is kept.
pub fn store_json(root: &std::path::Path) -> Value {
    use crate::db::{key, recovery};
    let path = root.join("issei.db");
    let encrypted = path.exists() && !crate::db::is_plaintext(&path).unwrap_or(true);
    let keychain = key::load(root).ok().flatten().is_some();
    let rollback = crate::db::upgrade::rollback_path(root);
    let mut v = json!({
        "path": path,
        "encrypted": encrypted,
        "rollback": rollback.exists().then_some(rollback),
        "key": {
            "service": key::SERVICE,
            "account": key::account_for(root),
            "present": keychain,
        },
    });
    let r = recovery_json(&recovery::status(root));
    for (k, val) in r.as_object().unwrap() {
        v[k] = val.clone();
    }
    v
}

/// `store where --json`: the store's folder and the two it moves
/// between (`db::store_root`, klug-paths' `legacy_dir` and `new_dir`),
/// each with the Keychain account issei files its key under there.
/// Nothing is read from the Keychain.
pub fn store_where(root: &std::path::Path) -> Value {
    use crate::db::key;
    use klug_paths::Product;
    let legacy = klug_paths::legacy_dir(Product::Issei);
    let new = klug_paths::new_dir(Product::Issei);
    let mut v = serde_json::Map::new();
    v.insert("root".into(), json!(root));
    v.insert("account".into(), json!(key::account_for(root)));
    v.insert(
        "issei_home".into(),
        json!(std::env::var_os(key::HOME_VAR).is_some()),
    );
    v.insert("legacy".into(), json!(legacy));
    v.insert(
        "legacy_account".into(),
        json!(legacy.as_deref().map(key::account_for)),
    );
    v.insert("new".into(), json!(new));
    v.insert(
        "new_account".into(),
        json!(new.as_deref().map(key::account_for)),
    );
    v.insert(
        "migrated".into(),
        json!(new.as_deref().is_some_and(std::path::Path::is_dir)),
    );
    Value::Object(v)
}

/// The same as one line of `issei doctor`.
pub fn store_line(root: &std::path::Path) -> String {
    use crate::db::{key, recovery};
    let path = root.join("issei.db");
    let how = if path.exists() && !crate::db::is_plaintext(&path).unwrap_or(true) {
        "encrypted (SQLCipher)"
    } else if path.exists() {
        "PLAINTEXT (migrates on the next open)"
    } else {
        "not created yet"
    };
    let rollback = crate::db::upgrade::rollback_path(root);
    let leftover = if rollback.exists() {
        format!(
            "; the plaintext copy from before the migration is still at {} (issei doctor deletes it)",
            rollback.display()
        )
    } else {
        String::new()
    };
    format!(
        "store: {how}; key in the {} ({} / {}); {}{leftover}",
        key::KEYSTORE,
        key::SERVICE,
        key::account_for(root),
        recovery::status(root).line()
    )
}

/// `issei restore [--dry-run] --json`: what was done (or would be),
/// then every open run with its owner, files and apps.
pub fn restore_json(r: &crate::launch::envwrite::Restored, dry_run: bool) -> Value {
    json!({
        "dry_run": dry_run,
        "restored": r.files,
        "resolved": r.resolved,
        "lost": r.lost,
        "stopped": r.stopped,
        "skipped": r.skipped,
        "errors": r.errors,
        "runs": r.runs.iter().map(run_plan_json).collect::<Vec<_>>(),
    })
}

fn run_plan_json(p: &crate::launch::envwrite::RunPlan) -> Value {
    let run = &p.run;
    json!({
        "run": run.run_id,
        "project": run.project_slug,
        "started_at": run.started_at,
        "owner": run.owner_pid.map(|pid| json!({"pid": pid, "alive": p.owner_alive})),
        "action": if p.skip() { "skip" } else { "restore" },
        "files": run.backups.iter().zip(&p.states).enumerate().map(|(i, (b, st))| {
            let done = p.outcomes.get(i);
            json!({
                "target": b.target,
                "backup": b.backup,
                "state": st.as_str(),
                "outcome": done.map(|o| o.as_str()),
                "error": done.and_then(|o| o.error(b)),
                "last_error": b.last_error,
            })
        }).collect::<Vec<_>>(),
        "apps": run.pids.iter().map(|q| json!({
            "app": q.app_id,
            "pid": q.pid,
            "program": q.program,
            "running": p.live.contains(&q.pid),
        })).collect::<Vec<_>>(),
    })
}

/// One open run as a line of `issei restore --dry-run`, then one
/// indented line per file whose last restore failed, with why.
pub fn run_plan_text(p: &crate::launch::envwrite::RunPlan) -> String {
    let mut s = run_line_text(p);
    for b in &p.run.backups {
        if let Some(e) = &b.last_error {
            s.push_str(&format!(
                "\n  {}: last restore failed: {e}",
                b.target.display()
            ));
        }
    }
    s
}

fn run_line_text(p: &crate::launch::envwrite::RunPlan) -> String {
    let run = &p.run;
    let who = match run.project_slug.as_deref() {
        Some(slug) => format!("run {} ({slug}, started {})", run.run_id, run.started_at),
        None => format!("run {} (started {})", run.run_id, run.started_at),
    };
    if p.owner_alive {
        format!(
            "{who}: issei {} is still running it; skipped",
            run.owner_pid.unwrap_or_default()
        )
    } else {
        use crate::launch::envwrite::FileState;
        let n = |want: FileState| p.states.iter().filter(|s| **s == want).count();
        let mut files = format!(
            "{} .env file(s) to put back",
            n(FileState::Backup) + n(FileState::Delete)
        );
        if n(FileState::Resolved) > 0 {
            files.push_str(&format!(", {} back already", n(FileState::Resolved)));
        }
        if n(FileState::Lost) > 0 {
            files.push_str(&format!(", {} LOST (backup gone)", n(FileState::Lost)));
        }
        format!(
            "{who}: {files}, {} of {} app(s) still running; would restore",
            p.live.len(),
            run.pids.len()
        )
    }
}

/// A pre-flight finding as one line of the `launch --json` stream.
pub fn preflight_json(f: &preflight::Finding) -> Value {
    json!({
        "type": "preflight",
        "level": f.level.as_str(),
        "app": f.app_id,
        "text": f.text,
    })
}

/// The venv an app runs in, for `planned`: `{"path", "source":
/// "found"|"set", "found_in": <dir>|null, "via": "env"|"activate"}`, or
/// `null`.
pub fn venv_json(v: Option<&crate::launch::venv::Venv>) -> Value {
    use crate::launch::venv::Source;
    match v {
        None => Value::Null,
        Some(v) => json!({
            "path": v.path,
            "source": match v.source { Source::Found(_) => "found", Source::Set => "set" },
            "found_in": match &v.source { Source::Found(d) => Some(d.clone()), Source::Set => None },
            "via": v.how.as_str(),
        }),
    }
}

/// The text launch's line for a debugpy app's Rust extension: `  rust:
/// python pid <n>, lldb attaches with "issei: <app> native (<env>)"
/// (crate <path>, symbols <s>)`.
fn native_line(config: &str, n: &crate::launch::native::DebugNative) -> String {
    let pid = n
        .python_pid
        .map(|p| p.to_string())
        .unwrap_or_else(|| "not found".into());
    let native = match config.rsplit_once(" (") {
        Some((a, env)) => format!("{a} native ({env}"),
        None => format!("{config} native"),
    };
    let crates: Vec<String> = n
        .native
        .crates
        .iter()
        .map(|c| c.display().to_string())
        .collect();
    let what = if crates.is_empty() {
        "no Rust extension found".to_string()
    } else {
        format!(
            "crate {}, symbols {}",
            crates.join(", "),
            n.native.symbols.as_str()
        )
    };
    format!("  rust: python pid {pid}, lldb attaches with \"{native}\" ({what})")
}

/// One run event as one line of the `launch --json` stream. `type` is
/// `planned`, `env`, `pre`, `spawned`, `output`, `up` (one app is
/// ready), `done` (a task finished with 0), `exited`, `fail`,
/// `debug_ready` (an app's debugger listens), `debug_fail`, `all_up`,
/// `teardown`, `launch_json` or `down` (the end: `.env` files are back).
pub fn run_event_json(ev: &RunEvent) -> Value {
    match ev {
        RunEvent::DebugReady {
            app_id,
            adapter,
            port,
            pid,
            root,
            cwd,
            launch_json,
            config,
            entry,
            native,
        } => {
            let mut v = json!({
                "type": "debug_ready",
                "app": app_id,
                "adapter": adapter.to_string(),
                "port": port,
                "pid": pid,
                "root": root,
                "cwd": cwd,
                "launch_json": launch_json,
                "config": config,
            });
            // 6.0.0: the program's entry file, only when known.
            if let Some(e) = entry {
                v["entry"] = json!(e);
            }
            // 7.4.0: a debugpy app's Rust extension and the Python pid
            // (null when not found), only when it has one.
            if let Some(n) = native {
                v["native"] = n.json();
            }
            v
        }
        RunEvent::DebugFailed {
            app_id,
            adapter,
            port,
            reason,
        } => json!({
            "type": "debug_fail",
            "app": app_id,
            "adapter": adapter.to_string(),
            "port": port,
            "reason": reason,
        }),
        RunEvent::Planned { apps } => json!({
            "type": "planned",
            "apps": apps.iter().map(|a| json!({
                "app": a.app_id,
                "kind": a.kind.to_string(),
                "role": a.role.to_string(),
                "port": a.port,
                "debug_port": a.debug_port,
                "argv": a.argv,
                "venv": venv_json(a.venv.as_ref()),
                "mode": a.mode.to_string(),
                "adapter": a.adapter.map(|k| k.to_string()),
            })).collect::<Vec<_>>(),
        }),
        RunEvent::EnvWritten {
            app_id,
            backed_up,
            policy,
            kept,
            restored_run,
        } => {
            json!({"type": "env", "app": app_id, "backed_up": backed_up,
                   "policy": policy.to_string(), "kept": kept,
                   "restored_run": restored_run})
        }
        RunEvent::PreStarted { app_id } => {
            json!({"type": "pre", "app": app_id, "phase": "start"})
        }
        RunEvent::PreDone { app_id, ok } => {
            json!({"type": "pre", "app": app_id, "phase": "done", "ok": ok})
        }
        RunEvent::Spawned { app_id, pid } => json!({"type": "spawned", "app": app_id, "pid": pid}),
        RunEvent::Output {
            app_id,
            stream,
            line,
        } => json!({
            "type": "output",
            "app": app_id,
            "stream": match stream { Stream::Stdout => "stdout", Stream::Stderr => "stderr" },
            "line": line,
        }),
        RunEvent::Ready { app_id } => json!({"type": "up", "app": app_id}),
        RunEvent::Done { app_id } => json!({"type": "done", "app": app_id}),
        RunEvent::Exited {
            app_id,
            code,
            signal,
        } => json!({"type": "exited", "app": app_id, "code": code, "signal": signal}),
        RunEvent::Failed { app_id, reason } => {
            json!({"type": "fail", "app": app_id, "reason": reason})
        }
        RunEvent::AllReady => json!({"type": "all_up"}),
        RunEvent::LaunchJsonWritten(p) => json!({"type": "launch_json", "path": p}),
        RunEvent::Teardown { reason, culprits } => {
            json!({"type": "teardown", "reason": reason, "culprits": culprits})
        }
        RunEvent::Stopped { restored, errors } => {
            json!({"type": "down", "restored": restored, "errors": errors})
        }
    }
}

/// One run event as a line of text: an app's output as `app │ line`
/// (`┃` for stderr; `|` and `!` when stdout is not a terminal), the
/// rest as `issei: …`.
pub fn run_event_text(ev: &RunEvent, tty: bool) -> String {
    match ev {
        RunEvent::Output {
            app_id,
            stream,
            line,
        } => {
            let tag = match (stream, tty) {
                (Stream::Stdout, true) => "│",
                (Stream::Stderr, true) => "┃",
                (Stream::Stdout, false) => "|",
                (Stream::Stderr, false) => "!",
            };
            format!("{app_id:<14}{tag} {line}")
        }
        RunEvent::Planned { apps } => format!(
            "issei: starting {}",
            apps.iter()
                .map(|a| match a.port {
                    Some(p) => format!("{}:{p}", a.app_id),
                    None => a.app_id.clone(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        ),
        RunEvent::EnvWritten {
            app_id,
            backed_up,
            policy,
            kept,
            restored_run,
        } => format!(
            "issei: {app_id}: .env written{}{}{}",
            if *backed_up {
                " (original backed up)"
            } else {
                ""
            },
            if *policy == crate::model::EnvPolicy::Replace {
                String::new()
            } else {
                format!(", {policy}: {kept} of its keys kept")
            },
            match restored_run {
                Some(run) => format!(", the backup run {run} left was put back first"),
                None => String::new(),
            }
        ),
        RunEvent::PreStarted { app_id } => format!("issei: {app_id}: pre-step running"),
        RunEvent::PreDone { app_id, ok } => format!(
            "issei: {app_id}: pre-step {}",
            if *ok { "done" } else { "failed" }
        ),
        RunEvent::Spawned { app_id, pid } => format!("issei: {app_id}: started (pid {pid})"),
        RunEvent::Ready { app_id } => format!("issei: {app_id}: up"),
        RunEvent::Done { app_id } => format!("issei: {app_id}: done"),
        RunEvent::Exited {
            app_id,
            code,
            signal,
        } => format!(
            "issei: {app_id}: exited ({})",
            match (code, signal) {
                (Some(c), _) => format!("code {c}"),
                (None, Some(s)) => format!("signal {s}"),
                (None, None) => "no status".to_string(),
            }
        ),
        RunEvent::Failed { app_id, reason } => format!("issei: {app_id}: FAILED: {reason}"),
        RunEvent::DebugReady {
            app_id,
            adapter,
            port,
            pid,
            launch_json,
            config,
            root,
            cwd,
            entry: _,
            native,
        } => {
            // Then, for an editor you attach from: the project's own
            // attach config on that port, and one to paste (5.0.0).
            let t = crate::debug::attach::Target {
                app_id: app_id.clone(),
                adapter: *adapter,
                port: *port,
                pid: *pid,
                cwd: cwd.clone(),
            };
            let mut s = format!(
                "issei: {app_id}: {}{}",
                crate::launch::state::debug_line(*adapter, *port, *pid),
                match launch_json {
                    Some(p) => format!(" (attach: \"{config}\" in {})", p.display()),
                    None => String::new(),
                }
            );
            for l in crate::debug::attach::lines(root, &t) {
                s.push('\n');
                s.push_str(&l);
            }
            // 7.4.0: the Rust side, for lldb.
            if let Some(n) = native {
                s.push('\n');
                s.push_str(&native_line(config, n));
            }
            s
        }
        RunEvent::DebugFailed {
            app_id,
            adapter,
            reason,
            ..
        } => format!("issei: {app_id}: debugger ({adapter}) not listening: {reason}"),
        RunEvent::AllReady => "issei: all apps are up (Ctrl-C stops them)".to_string(),
        RunEvent::LaunchJsonWritten(p) => format!("issei: wrote {}", p.display()),
        RunEvent::Teardown { reason, culprits } => format!(
            "issei: tearing down: {reason}{}",
            if culprits.is_empty() {
                String::new()
            } else {
                format!(" ({})", culprits.join(", "))
            }
        ),
        RunEvent::Stopped { restored, errors } => format!(
            "issei: stopped; {restored} .env file(s) restored{}",
            if errors.is_empty() {
                String::new()
            } else {
                format!("; errors: {}", errors.join(", "))
            }
        ),
    }
}

/// One key of `issei env diff`: how the app's process environment
/// differs from the caller's (the shell `issei env diff` was typed in).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EnvDiffRow {
    pub app: String,
    pub key: String,
    /// `added`, `changed`, `removed`, or `same` (with `--all` only).
    pub change: &'static str,
    /// Where the app's value comes from: `shell` (the login shell's
    /// startup files), `imported: gitops` / `.env` / `edited` /
    /// `derived` / `issei env`, `app's env file`, `command`, `issei:
    /// venv` / `node_modules/.bin` / `launch PATH setting` / `port`,
    /// `yours` (this shell's, passed on as it is).
    pub source: String,
    /// The app's value (`None` when removed); a secret's is the mask.
    pub value: Option<String>,
    /// This shell's value (`None` when it has none); masked alike.
    pub was: Option<String>,
    pub secret: bool,
}

/// The app's environment against `ours` (the caller's), key by key:
/// what is added, changed or removed and where each comes from; `all`
/// keeps the keys passed on as they are too. A key secret by its name
/// or value (either side), or marked so in the store, shows the mask.
pub fn env_diff(
    a: &crate::launch::AppLaunch,
    ours: &BTreeMap<String, String>,
    all: bool,
) -> Vec<EnvDiffRow> {
    let theirs = a.process_env(ours.clone().into_iter());
    let keys: std::collections::BTreeSet<&String> = theirs.keys().chain(ours.keys()).collect();
    let mut rows = Vec::new();
    for k in keys {
        let (now, before) = (theirs.get(k), ours.get(k));
        let change = match (now, before) {
            (Some(n), Some(b)) if n == b => "same",
            (Some(_), Some(_)) => "changed",
            (Some(_), None) => "added",
            (None, _) => "removed",
        };
        if change == "same" && !all {
            continue;
        }
        let source = if let Some(o) = a.origins.get(k).filter(|_| now.is_some()) {
            o.clone()
        } else if a.env_unset.contains(k) {
            if a.venv.is_some() {
                "issei: venv".into()
            } else {
                "issei".into()
            }
        } else if a.base.set.iter().any(|(s, _)| s == k) || a.base.unset.contains(k) {
            "shell".into()
        } else {
            "yours".into()
        };
        let secret = a.secret_keys.contains(k)
            || now.is_some_and(|v| crate::envfile::is_secret_pair(k, v))
            || before.is_some_and(|v| crate::envfile::is_secret_pair(k, v));
        let shown = |v: Option<&String>| {
            v.map(|v| {
                if secret && !v.is_empty() {
                    MASK.to_string()
                } else {
                    v.clone()
                }
            })
        };
        rows.push(EnvDiffRow {
            app: a.app_id.clone(),
            key: k.clone(),
            change,
            source,
            value: shown(now),
            was: shown(before),
            secret,
        });
    }
    rows
}

/// [`env_diff`]'s rows as text, one line each: `+ KEY=value  [source]`,
/// `~ KEY: was → value  [source]`, `- KEY  [source]`, `= KEY=value`.
pub fn env_diff_line(r: &EnvDiffRow) -> String {
    let v = |o: &Option<String>| o.clone().unwrap_or_default();
    match r.change {
        "added" => format!("  + {}={}  [{}]", r.key, v(&r.value), r.source),
        "changed" => format!(
            "  ~ {}: {} → {}  [{}]",
            r.key,
            v(&r.was),
            v(&r.value),
            r.source
        ),
        "removed" => format!("  - {}  [{}]", r.key, r.source),
        _ => format!("  = {}={}  [{}]", r.key, v(&r.value), r.source),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::AppSummary;
    use crate::model::{AppKind, AppRole};

    #[test]
    fn run_events_have_a_type_and_plain_text() {
        let evs = [
            RunEvent::Planned {
                apps: vec![AppSummary {
                    app_id: "web".into(),
                    kind: AppKind::Node,
                    role: AppRole::Service,
                    port: Some(3000),
                    debug_port: None,
                    argv: vec!["npm".into(), "start".into()],
                    venv: None,
                    mode: crate::model::Mode::Debug,
                    adapter: Some(crate::model::DebugKind::Debugpy),
                }],
            },
            RunEvent::EnvWritten {
                app_id: "web".into(),
                backed_up: true,
                policy: crate::model::EnvPolicy::Replace,
                kept: 0,
                restored_run: None,
            },
            RunEvent::PreStarted {
                app_id: "web".into(),
            },
            RunEvent::PreDone {
                app_id: "web".into(),
                ok: true,
            },
            RunEvent::Spawned {
                app_id: "web".into(),
                pid: 7,
            },
            RunEvent::Output {
                app_id: "web".into(),
                stream: Stream::Stderr,
                line: "warn".into(),
            },
            RunEvent::Ready {
                app_id: "web".into(),
            },
            RunEvent::Done {
                app_id: "web".into(),
            },
            RunEvent::Exited {
                app_id: "web".into(),
                code: None,
                signal: Some(15),
            },
            RunEvent::Failed {
                app_id: "web".into(),
                reason: "port".into(),
            },
            RunEvent::DebugReady {
                app_id: "web".into(),
                adapter: crate::model::DebugKind::Debugpy,
                port: Some(5678),
                pid: 7,
                root: "/r".into(),
                cwd: "/r/web".into(),
                launch_json: Some("/r/.vscode/launch.json".into()),
                config: "issei: web (local)".into(),
                entry: None,
                native: None,
            },
            RunEvent::DebugFailed {
                app_id: "web".into(),
                adapter: crate::model::DebugKind::Node,
                port: Some(9229),
                reason: "service exited (code 1)".into(),
            },
            RunEvent::AllReady,
            RunEvent::LaunchJsonWritten("/r/.vscode/launch.json".into()),
            RunEvent::Teardown {
                reason: "web died".into(),
                culprits: vec!["web".into()],
            },
            RunEvent::Stopped {
                restored: 1,
                errors: vec![],
            },
        ];
        let types: Vec<String> = evs
            .iter()
            .map(|e| run_event_json(e)["type"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            types,
            [
                "planned",
                "env",
                "pre",
                "pre",
                "spawned",
                "output",
                "up",
                "done",
                "exited",
                "fail",
                "debug_ready",
                "debug_fail",
                "all_up",
                "launch_json",
                "teardown",
                "down"
            ]
        );
        assert_eq!(
            run_event_json(&evs[10]),
            json!({"type": "debug_ready", "app": "web", "adapter": "debugpy",
                   "port": 5678, "pid": 7, "root": "/r", "cwd": "/r/web",
                   "launch_json": "/r/.vscode/launch.json",
                   "config": "issei: web (local)"})
        );
        // 6.0.0: `entry` only when the program's file is known.
        let with_entry = RunEvent::DebugReady {
            app_id: "web".into(),
            adapter: crate::model::DebugKind::Debugpy,
            port: Some(5678),
            pid: 7,
            root: "/r".into(),
            cwd: "/r/web".into(),
            launch_json: None,
            config: "issei: web (local)".into(),
            entry: Some("/r/web/server.py".into()),
            native: None,
        };
        assert_eq!(run_event_json(&with_entry)["entry"], "/r/web/server.py");
        assert_eq!(
            run_event_json(&with_entry).as_object().unwrap().len(),
            run_event_json(&evs[10]).as_object().unwrap().len() + 1,
            "one field added, none renamed"
        );
        // 7.4.0: a debugpy app's Rust extension, appended.
        let native = |python_pid| {
            RunEvent::DebugReady {
            app_id: "web".into(),
            adapter: crate::model::DebugKind::Debugpy,
            port: Some(5678),
            pid: 7,
            root: "/r".into(),
            cwd: "/r/web".into(),
            launch_json: Some("/r/.vscode/launch.json".into()),
            config: "issei: web (local)".into(),
            entry: None,
            native: Some(crate::launch::native::DebugNative {
                python_pid,
                native: crate::launch::native::Native {
                    crates: vec!["/r/nativedemo".into()],
                    modules: vec!["/r/web/.venv/lib/python3.12/site-packages/nativedemo/nativedemo.cpython-312-darwin.so".into()],
                    symbols: crate::launch::native::Symbols::Yes,
                    by: crate::launch::native::NativeBy::Venv,
                },
            }),
        }
        };
        let mut want = run_event_json(&evs[10]);
        want["native"] = json!({"python_pid": 4242, "crates": ["/r/nativedemo"],
            "modules": ["/r/web/.venv/lib/python3.12/site-packages/nativedemo/nativedemo.cpython-312-darwin.so"],
            "symbols": "yes", "by": "venv"});
        assert_eq!(
            run_event_json(&native(Some(4242))),
            want,
            "the rest unchanged"
        );
        assert_eq!(
            run_event_json(&native(None))["native"]["python_pid"],
            Value::Null
        );
        let text = run_event_text(&native(Some(4242)), false);
        assert!(
            text.starts_with(&run_event_text(&evs[10], false)),
            "the lines before kept:\n{text}"
        );
        assert!(
            text.ends_with("\n  rust: python pid 4242, lldb attaches with \"issei: web native (local)\" (crate /r/nativedemo, symbols yes)"),
            "{text}"
        );
        assert_eq!(
            run_event_text(&evs[10], false),
            "issei: web: debugger listening on 127.0.0.1:5678 (debugpy) (attach: \"issei: web (local)\" in /r/.vscode/launch.json)\n  attach config (VS Code launch.json): {\"connect\":{\"host\":\"127.0.0.1\",\"port\":5678},\"justMyCode\":false,\"name\":\"Attach web (issei)\",\"pathMappings\":[{\"localRoot\":\"/r/web\",\"remoteRoot\":\"/r/web\"}],\"request\":\"attach\",\"type\":\"debugpy\"}"
        );
        assert_eq!(
            run_event_json(&evs[11]),
            json!({"type": "debug_fail", "app": "web", "adapter": "node",
                   "port": 9229, "reason": "service exited (code 1)"})
        );
        let planned = run_event_json(&evs[0]);
        assert_eq!(planned["apps"][0]["mode"], "debug");
        assert_eq!(planned["apps"][0]["adapter"], "debugpy");
        assert_eq!(run_event_text(&evs[5], true), "web           ┃ warn");
        assert_eq!(run_event_text(&evs[5], false), "web           ! warn");
        assert_eq!(
            run_event_text(&evs[8], false),
            "issei: web: exited (signal 15)"
        );
        assert!(run_event_text(&evs[0], false).contains("web:3000"));
        for e in &evs {
            let t = run_event_text(e, false);
            assert!(t.is_ascii() || matches!(e, RunEvent::Output { .. }), "{t}");
        }
    }
}

/// `42s`, `42m`, `2h 5m`.
pub fn fmt_secs(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// `issei token`'s status: where the token came from and how long it
/// is good for. Never the token.
pub fn token_line(t: &crate::work::oauth::Obtained, now: i64) -> String {
    let from = if t.fetched { "fetched" } else { "cached" };
    match t.expires_in(now) {
        Some(s) => format!("token: {from}, expires in {}", fmt_secs(s)),
        None => format!(
            "token: {from}, no expiry given (reused for {}s)",
            crate::db::NO_EXPIRY_REUSE_SECS
        ),
    }
}

/// `issei token --json`.
pub fn token_json(t: &crate::work::oauth::Obtained, host: &str, now: i64) -> Value {
    json!({
        "source": if t.fetched { "fetched" } else { "cache" },
        "expires_at": (t.expires_at > 0).then_some(t.expires_at),
        "expires_in": t.expires_in(now),
        "endpoint_host": host,
    })
}

/// One setting for `issei settings get`: the key, the tab's label,
/// the kind, and the value as it may be shown (a secret masked).
pub fn setting_json(f: &crate::tui::views::settings::Field, cfg: &crate::config::Config) -> Value {
    use crate::tui::views::settings as tab;
    let key = tab::key_of(f.label);
    let mut j = json!({
        "key": key,
        "label": f.label,
        "kind": f.kind.as_str(),
        "secret": tab::is_secret(f),
        "value": tab::shown(f, cfg),
    });
    // 6.0.0: the terminal flag's value is the effective one; `auto` says
    // it was decided from the command (never set). Its presence is how
    // Pluck knows this Issei decides (an older one shows a stored bool
    // it wrote from its first editor, which Pluck must not trust).
    if key == tab::TERMINAL_KEY {
        j["auto"] = Value::Bool(cfg.editor.terminal.is_none());
    }
    j
}

/// What `issei token test` found, step by step; `error` is the step
/// that failed. Holds no story text and no token.
#[derive(Debug, Default)]
pub struct TokenTest {
    /// `api` or `jira`.
    pub source: &'static str,
    pub site: String,
    /// The token step: `cache` / `fetched` and the seconds left, or
    /// `None` when the source takes no bearer token.
    pub token: Option<(&'static str, Option<i64>)>,
    /// The call made: method, host, path, status.
    pub call: Option<(String, String, String, u16)>,
    /// What came back, as fields: `key`, `summary_chars`, `status`,
    /// `issue_type` for an issue; `user` for `/myself`.
    pub found: Option<Value>,
    pub error: Option<String>,
}

impl TokenTest {
    pub fn json(&self) -> Value {
        json!({
            "ok": self.error.is_none(),
            "source": self.source,
            "site": self.site,
            "token": self.token.map(|(s, left)| json!({"source": s, "expires_in": left})),
            "call": self.call.as_ref().map(|(m, h, p, st)| json!({"method": m, "host": h, "path": p, "status": st})),
            "found": self.found,
            "error": self.error,
        })
    }

    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.source.is_empty() {
            out.push(format!(
                "source: {} ({})",
                if self.source == "api" {
                    "the story API"
                } else {
                    "Jira"
                },
                self.site
            ));
        }
        match self.token {
            Some((s, left)) => {
                let s = if s == "cache" { "cached" } else { s };
                out.push(match left {
                    Some(left) => format!("token: {s}, expires in {}", fmt_secs(left)),
                    None => format!("token: {s}, no expiry given"),
                });
            }
            None if self.source == "jira" => {
                out.push("token: none needed (Jira takes work: jira token directly)".into())
            }
            None if self.source == "api" && self.error.is_none() || self.call.is_some() => {
                out.push("token: none (no token: url set, the API is called without one)".into())
            }
            None => {}
        }
        if let Some((m, h, p, st)) = &self.call {
            out.push(format!("{m} {h}{p} → HTTP {st}"));
        }
        if let Some(f) = &self.found {
            if let Some(u) = f["user"].as_str() {
                out.push(format!("found: user {u}"));
            } else {
                out.push(format!(
                    "found: {} (summary {} chars, status {}, type {})",
                    f["key"].as_str().unwrap_or("?"),
                    f["summary_chars"],
                    f["status"].as_str().unwrap_or("-"),
                    f["issue_type"].as_str().unwrap_or("-"),
                ));
            }
        } else if self.error.is_none() && self.call.is_none() {
            out.push("story: not called (give a KEY to fetch one)".into());
        }
        out
    }
}

/// Run `issei token test`: the token, then the story (or `/myself`).
pub async fn token_test(
    cfg: &crate::config::WorkConfig,
    r: &crate::work::jira::JiraRef,
    store: Option<&std::path::Path>,
) -> TokenTest {
    use crate::work::{jira, oauth, story_api};
    let mut t = TokenTest::default();
    let src = match story_api::source(cfg, r) {
        Ok(s) => s,
        Err(e) => {
            t.error = Some(e);
            return t;
        }
    };
    t.site = src.site().to_string();
    let now = crate::db::now_secs();
    match src {
        story_api::Source::Api(_) => {
            t.source = "api";
            let tc = match story_api::token_config(cfg) {
                Ok(tc) => tc,
                Err(e) => {
                    t.error = Some(e.to_string());
                    return t;
                }
            };
            let client = match story_api::client() {
                Ok(c) => c,
                Err(e) => {
                    t.error = Some(e.to_string());
                    return t;
                }
            };
            let mut bearer = None;
            if let Some(tc) = &tc {
                match oauth::obtain(&client, tc, store, false).await {
                    Ok(o) => {
                        t.token = Some((
                            if o.fetched { "fetched" } else { "cache" },
                            o.expires_in(now),
                        ));
                        bearer = Some(o.access_token);
                    }
                    Err(e) => {
                        t.error = Some(e);
                        return t;
                    }
                }
            }
            if r.key.is_empty() {
                return t;
            }
            match story_api::call(cfg, &r.key, bearer.as_deref()).await {
                Ok((method, status, text)) => {
                    let url = cfg.story_api_url.trim();
                    let host = oauth::host_of(url);
                    let path = url
                        .split_once("://")
                        .map(|(_, rest)| rest)
                        .unwrap_or(url)
                        .find('/')
                        .map(|i| {
                            url.split_once("://").map(|(_, rest)| rest).unwrap_or(url)[i..]
                                .to_string()
                        })
                        .unwrap_or_else(|| "/".into());
                    t.call = Some((method.to_string(), host, path, status));
                    if (200..300).contains(&status) {
                        t.found = Some(found_json(&story_api::from_reply(&t.site, &r.key, &text)));
                    } else {
                        if status == 401
                            && let Some(tc) = &tc
                        {
                            oauth::forget(tc, store);
                        }
                        t.error = Some(format!(
                            "{} (HTTP {status} for {})",
                            story_api::status_hint(status),
                            r.key
                        ));
                    }
                }
                Err(e) => t.error = Some(format!("{e:#}")),
            }
        }
        story_api::Source::Jira(site) => {
            t.source = "jira";
            let path = if r.key.is_empty() {
                jira::MYSELF_PATH.to_string()
            } else {
                jira::issue_path(&r.key)
            };
            let url = format!("{}{path}", site.trim_end_matches('/'));
            match jira::get(cfg, &url).await {
                Ok((status, body)) => {
                    let shown_path = path.split('?').next().unwrap_or(&path).to_string();
                    t.call = Some(("GET".into(), oauth::host_of(&site), shown_path, status));
                    if (200..300).contains(&status) {
                        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                        if r.key.is_empty() {
                            let user = v["displayName"]
                                .as_str()
                                .or(v["name"].as_str())
                                .unwrap_or("?");
                            t.found = Some(json!({"user": user}));
                        } else {
                            t.found = Some(found_json(&jira::from_json(&site, &r.key, &v)));
                        }
                    } else {
                        t.error = Some(format!(
                            "{} (HTTP {status}{})",
                            jira::status_hint(status),
                            if r.key.is_empty() {
                                String::new()
                            } else {
                                format!(" for {}", r.key)
                            }
                        ));
                    }
                }
                Err(e) => t.error = Some(format!("{e:#}")),
            }
        }
    }
    t
}

/// An issue as fields only: never its text.
fn found_json(f: &crate::work::jira::Fetched) -> Value {
    json!({
        "key": f.key,
        "summary_chars": f.summary.chars().count(),
        "status": f.status,
        "issue_type": f.issue_type,
    })
}
