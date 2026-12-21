//! "Restart under earwig": stop a running program and start it again as
//! a launched session, with the same executable, arguments, working
//! directory and environment, so earwig reads its output (and, with the
//! proxy, decrypts its HTTPS).
//!
//! macOS gives no way to read another program's terminal, so restarting
//! is the only way to see the output of a program that prints to one.
//!
//! [`crate::restart_plan_for`] decides what to restart: the watched process, or the top of
//! its wrapper chain (`uv run server.py`, `npm run dev`, a reloader
//! parent), climbing while the parent belongs to the same job (process
//! group) and user and is not an interactive shell or terminal. It
//! refuses other users' and system processes. [`crate::Session::restart`]
//! carries the plan out.

use std::collections::BTreeSet;

use crate::overview::{ProcArgs, ProcBrief, RuntimeKind, runtime_from_exe};

/// Programs that start a job but are not part of it: restarting stops
/// below them.
const NOT_WRAPPERS: &[&str] = &[
    "launchd",
    "login",
    "sshd",
    "sshd-session",
    "tmux",
    "screen",
    "script",
    "zellij",
    "sudo",
    "su",
    "earwig",
    "Terminal",
    "iTerm2",
    "Code Helper",
    "Electron",
    "kitty",
    "alacritty",
    "wezterm-gui",
    "ghostty",
    // Linux: init, the X session and its window manager, terminals.
    "systemd",
    "init",
    "xinit",
    "Xorg",
    "dwm",
    "tatami",
    "xterm",
    "st",
    "urxvt",
    "foot",
    "konsole",
    "gnome-terminal-server",
];

const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh", "nu", "xonsh", "pwsh",
];

/// Paths of programs earwig will not stop.
const SYSTEM_PREFIXES: &[&str] = &[
    "/System/",
    "/usr/libexec/",
    "/usr/sbin/",
    "/sbin/",
    "/Library/Apple/",
    "/usr/lib/systemd/",
    "/lib/systemd/",
];

fn base(name: &str) -> &str {
    let n = name.rsplit('/').next().unwrap_or(name);
    n.trim_start_matches('-')
}

/// A shell the user types into (no `-c`): the restart stops below it.
pub fn is_interactive_shell(p: &ProcBrief) -> bool {
    let first = p.command.split_whitespace().next().unwrap_or(&p.name);
    let is_shell = SHELLS.contains(&base(&p.name)) || SHELLS.contains(&base(first));
    is_shell && !p.command.split_whitespace().any(|w| w == "-c")
}

/// What restarting will do. Built by [`crate::restart_plan_for`]; shown to the user before
/// anything is stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RestartPlan {
    /// The process earwig watched.
    pub watched: ProcBrief,
    /// The process that will be stopped and started again.
    pub target: ProcBrief,
    /// From the watched process up to the target (watched first).
    pub chain: Vec<ProcBrief>,
    /// Why the target was picked.
    pub why: String,
    /// The program to start (absolute path).
    pub executable: String,
    /// Arguments, `argv[0]` first.
    pub argv: Vec<String>,
    pub cwd: String,
    /// Environment variable names passed on (values are not shown).
    pub env_names: Vec<String>,
    /// Variables earwig adds (shown with values; nothing secret).
    pub env_added: Vec<(String, String)>,
    /// Listening ports to wait for before starting again.
    pub ports: Vec<u16>,
    /// Things the user should know (an orphaned process, a supervisor).
    pub warnings: Vec<String>,
    /// The environment to start with (values; not displayed).
    pub(crate) env: Vec<(String, String)>,
    /// The target's start time, so a reused pid is never stopped.
    pub(crate) target_started_ms: Option<u64>,
}

impl RestartPlan {
    /// The command line, quoted for a shell, to show.
    pub fn command_line(&self) -> String {
        self.argv
            .iter()
            .map(|a| shell_quote(a))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Quote for display in a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Pick the process to restart: climb from `watched` through `lineage`
/// (parent first) while the parent is the same user's, in the same job,
/// not a shell the user types into and not a terminal or multiplexer.
/// Returns the target, the chain (watched first) and why.
pub fn pick_target(
    watched: &ProcBrief,
    lineage: &[ProcBrief],
) -> (ProcBrief, Vec<ProcBrief>, String) {
    let mut chain = vec![watched.clone()];
    for parent in lineage {
        if parent.pid <= 1
            || parent.uid != watched.uid
            || parent.pgid != watched.pgid
            || is_interactive_shell(parent)
            || NOT_WRAPPERS.contains(&base(&parent.name))
        {
            break;
        }
        chain.push(parent.clone());
    }
    let target = chain.last().cloned().unwrap_or_else(|| watched.clone());
    let why = if chain.len() == 1 {
        match lineage.first() {
            Some(p) if is_interactive_shell(p) => format!(
                "{} was started from the shell {}",
                watched.label(),
                p.label()
            ),
            Some(p) => format!(
                "{} is not part of a wrapper (its parent {} is not in the same job)",
                watched.label(),
                p.label()
            ),
            None => format!("{} has no parent to restart instead", watched.label()),
        }
    } else {
        format!(
            "{} was started by {}; restarting {} so the whole chain ({}) starts again",
            watched.label(),
            chain[1..]
                .iter()
                .map(ProcBrief::label)
                .collect::<Vec<_>>()
                .join(" < "),
            target.label(),
            chain
                .iter()
                .rev()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(" > ")
        )
    };
    (target, chain, why)
}

/// Can earwig restart this process at all? `Err` says why not.
pub fn check_allowed(
    target: &ProcBrief,
    my_uid: u32,
    my_pid: u32,
    my_ancestors: &[u32],
) -> Result<(), String> {
    if target.pid <= 1 {
        return Err("launchd cannot be restarted".into());
    }
    if target.uid != Some(my_uid) {
        return Err(format!(
            "{} belongs to another user{}; earwig only restarts your own processes",
            target.label(),
            target
                .uid
                .map(|u| format!(" (uid {u})"))
                .unwrap_or_default()
        ));
    }
    if target.pid == my_pid || my_ancestors.contains(&target.pid) {
        return Err(format!(
            "{} is earwig itself or runs it; restarting it would stop earwig",
            target.label()
        ));
    }
    if let Some(exe) = &target.executable
        && SYSTEM_PREFIXES.iter().any(|p| exe.starts_with(p))
    {
        return Err(format!(
            "{} is a system program ({exe}); earwig does not restart those",
            target.label()
        ));
    }
    Ok(())
}

/// Variables earwig adds, unless already set, when any program in the
/// chain (`uv run` starts Python) runs on a runtime that needs them:
/// Python buffers output written to a pipe, which would hold back logs
/// (uvicorn's access log goes to stdout).
pub fn added_env(exes: &[&str], env: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let has = |k: &str| env.iter().any(|(n, _)| n == k);
    let python = exes
        .iter()
        .any(|e| runtime_from_exe(e) == RuntimeKind::Python);
    if python && !has("PYTHONUNBUFFERED") {
        out.push(("PYTHONUNBUFFERED".to_string(), "1".to_string()));
    }
    out
}

/// Build the plan from what is known about the processes. Pure, for
/// tests; [`crate::Session::restart_plan`] gathers the inputs.
#[allow(clippy::too_many_arguments)]
pub fn plan_from(
    watched: &ProcBrief,
    lineage: &[ProcBrief],
    target_args: impl FnOnce(u32) -> Result<ProcArgs, String>,
    target_cwd: impl FnOnce(u32) -> Result<String, String>,
    ports: Vec<u16>,
    my_uid: u32,
    my_pid: u32,
    my_ancestors: &[u32],
) -> Result<RestartPlan, String> {
    check_allowed(watched, my_uid, my_pid, my_ancestors)?;
    let (target, chain, why) = pick_target(watched, lineage);
    check_allowed(&target, my_uid, my_pid, my_ancestors)?;
    let args = target_args(target.pid)
        .map_err(|e| format!("cannot read how {} was started: {e}", target.label()))?;
    if args.argv.is_empty() {
        return Err(format!(
            "{} has no arguments to start it again with",
            target.label()
        ));
    }
    let cwd = target_cwd(target.pid).map_err(|e| {
        format!(
            "cannot read the working directory of {}: {e}",
            target.label()
        )
    })?;
    // The path it was started by (a venv's `bin/python3` symlink matters
    // to Python), made absolute; else the resolved executable.
    let launched_as = std::path::Path::new(&cwd).join(&args.exec_path);
    let executable = if args.exec_path.starts_with('/') {
        args.exec_path.clone()
    } else if !args.exec_path.is_empty() && launched_as.exists() {
        launched_as.to_string_lossy().into_owned()
    } else {
        target
            .executable
            .clone()
            .ok_or_else(|| format!("the executable of {} is not known", target.label()))?
    };
    let exes: Vec<&str> = chain
        .iter()
        .map(|p| p.executable.as_deref().unwrap_or(&p.name))
        .chain([executable.as_str()])
        .collect();
    let env_added = added_env(&exes, &args.env);
    let mut warnings = Vec::new();
    if target.ppid == 1 {
        warnings.push(format!(
            "{} was started by launchd (a login item or agent?): launchd may start its own copy again",
            target.label()
        ));
    }
    if chain.len() > 1 {
        warnings.push(format!(
            "{} processes stop: {}",
            chain.len(),
            chain
                .iter()
                .map(ProcBrief::label)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let env_names: BTreeSet<String> = args.env.iter().map(|(k, _)| k.clone()).collect();
    Ok(RestartPlan {
        watched: watched.clone(),
        target_started_ms: target.started_ms,
        target,
        chain,
        why,
        executable,
        argv: args.argv,
        cwd,
        env_names: env_names.into_iter().collect(),
        env_added,
        ports,
        warnings,
        env: args.env,
    })
}

impl RestartPlan {
    /// A plan from given facts (no process is looked at), as if the
    /// user owned `watched`. For demos and screenshots.
    #[doc(hidden)]
    pub fn from_parts(
        watched: &ProcBrief,
        lineage: &[ProcBrief],
        args: ProcArgs,
        cwd: &str,
        ports: Vec<u16>,
    ) -> Result<RestartPlan, String> {
        let uid = watched.uid.unwrap_or(501);
        plan_from(
            watched,
            lineage,
            move |_| Ok(args),
            |_| Ok(cwd.to_string()),
            ports,
            uid,
            0,
            &[],
        )
    }
}

/// How to restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestartOptions {
    /// Start through earwig's HTTPS proxy (decrypts its HTTPS; needs the
    /// `proxy` feature).
    pub proxy: bool,
    /// Start with MallocStackLogging (allocation stacks; slower).
    pub malloc_stacks: bool,
    /// Open Node's inspector in every node process
    /// ([`crate::ProfileOptions::node_inspect`]).
    pub node_inspect: bool,
    /// After SIGTERM, wait this long before SIGKILL.
    pub term_timeout: std::time::Duration,
    /// Wait at most this long for the listening ports to be free.
    pub port_timeout: std::time::Duration,
}

impl Default for RestartOptions {
    fn default() -> Self {
        RestartOptions {
            proxy: false,
            malloc_stacks: false,
            node_inspect: false,
            term_timeout: std::time::Duration::from_secs(8),
            port_timeout: std::time::Duration::from_secs(10),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, name: &str, command: &str, pgid: u32) -> ProcBrief {
        ProcBrief {
            pid,
            ppid,
            name: name.into(),
            command: command.into(),
            executable: Some(format!("/opt/bin/{name}")),
            uid: Some(501),
            pgid: Some(pgid),
            tty_dev: Some(0x1000_0004),
            started_ms: Some(1_700_000_000_000 + u64::from(pid)),
        }
    }

    fn args(argv: &[&str]) -> Result<ProcArgs, String> {
        Ok(ProcArgs {
            exec_path: "/Users/me/app/.venv/bin/python3".into(),
            argv: argv.iter().map(|s| s.to_string()).collect(),
            env: vec![
                ("HOME".into(), "/Users/me".into()),
                ("API_TOKEN".into(), "secret".into()),
            ],
        })
    }

    #[test]
    fn plain_process_under_a_shell_is_restarted_itself() {
        let app = p(300, 200, "python3.12", ".venv/bin/python3 server.py", 300);
        let shell = p(200, 100, "zsh", "-zsh", 200);
        let term = p(
            100,
            1,
            "Terminal",
            "/System/Applications/Utilities/Terminal.app",
            100,
        );
        let plan = plan_from(
            &app,
            &[shell, term],
            |_| args(&[".venv/bin/python3", "server.py"]),
            |_| Ok("/Users/me/app".into()),
            vec![8000],
            501,
            999,
            &[],
        )
        .unwrap();
        assert_eq!(plan.target.pid, 300);
        assert_eq!(plan.chain.len(), 1);
        assert!(
            plan.why.contains("started from the shell zsh (200)"),
            "{}",
            plan.why
        );
        assert_eq!(plan.executable, "/Users/me/app/.venv/bin/python3");
        assert_eq!(plan.command_line(), ".venv/bin/python3 server.py");
        assert_eq!(plan.env_names, vec!["API_TOKEN", "HOME"]);
        assert_eq!(
            plan.env_added,
            vec![("PYTHONUNBUFFERED".to_string(), "1".to_string())]
        );
        assert_eq!(plan.ports, vec![8000]);
        assert!(plan.warnings.is_empty());
    }

    #[test]
    fn wrapper_chain_climbs_to_the_top_of_the_job() {
        // zsh > uv run server.py > python server.py (same job).
        let py = p(302, 301, "python3", "python server.py", 301);
        let uv = p(301, 200, "uv", "uv run server.py", 301);
        let shell = p(200, 100, "zsh", "-zsh", 200);
        let (t, chain, why) = pick_target(&py, &[uv.clone(), shell.clone()]);
        assert_eq!(t.pid, 301);
        assert_eq!(chain.len(), 2);
        assert!(why.contains("uv > python3"), "{why}");
        // `uv` itself is not Python, but what it starts is: unbuffered.
        let plan = plan_from(
            &py,
            &[uv.clone(), shell.clone()],
            |_| {
                Ok(ProcArgs {
                    exec_path: "/opt/homebrew/bin/uv".into(),
                    argv: vec!["uv".into(), "run".into(), "server.py".into()],
                    env: vec![],
                })
            },
            |_| Ok("/p".into()),
            vec![],
            501,
            9,
            &[],
        )
        .unwrap();
        assert_eq!(plan.executable, "/opt/homebrew/bin/uv");
        assert_eq!(plan.env_added[0].0, "PYTHONUNBUFFERED");

        // npm run dev > sh -c vite > node vite: `sh -c` is a wrapper.
        let node = p(403, 402, "node", "node /p/node_modules/.bin/vite", 401);
        let sh = p(402, 401, "sh", "sh -c vite", 401);
        let npm = p(401, 200, "node", "npm run dev", 401);
        let (t, chain, _) = pick_target(&node, &[sh, npm, shell.clone()]);
        assert_eq!((t.pid, chain.len()), (401, 3));

        // A reloader parent (uvicorn --reload) and its worker.
        let worker = p(
            502,
            501,
            "python3",
            "python -c from multiprocessing...",
            501,
        );
        let reloader = p(501, 200, "python3", "uvicorn app:app --reload", 501);
        let (t, _, _) = pick_target(&worker, &[reloader, shell.clone()]);
        assert_eq!(t.pid, 501);

        // A different job stops the climb (a supervisor that started it
        // in its own process group).
        let child = p(602, 601, "python3", "python worker.py", 602);
        let sup = p(601, 200, "honcho", "honcho start", 601);
        let (t, chain, why) = pick_target(&child, &[sup, shell.clone()]);
        assert_eq!((t.pid, chain.len()), (602, 1));
        assert!(why.contains("not in the same job"), "{why}");

        // tmux and other users' parents stop it too.
        let a = p(702, 701, "python3", "python a.py", 701);
        let tmux = p(701, 1, "tmux", "tmux", 701);
        assert_eq!(pick_target(&a, &[tmux]).0.pid, 702);
        let mut root_parent = p(801, 1, "runner", "runner", 802);
        root_parent.uid = Some(0);
        let b = p(802, 801, "python3", "python b.py", 802);
        assert_eq!(pick_target(&b, &[root_parent]).0.pid, 802);
    }

    #[test]
    fn refusals() {
        let mut other = p(300, 200, "postgres", "postgres -D /x", 300);
        other.uid = Some(70);
        let e = plan_from(
            &other,
            &[],
            |_| args(&["x"]),
            |_| Ok("/".into()),
            vec![],
            501,
            9,
            &[],
        )
        .unwrap_err();
        assert!(e.contains("another user (uid 70)"), "{e}");

        let mut sys = p(300, 1, "mDNSResponder", "x", 300);
        sys.executable = Some("/usr/sbin/mDNSResponder".into());
        let e = plan_from(
            &sys,
            &[],
            |_| args(&["x"]),
            |_| Ok("/".into()),
            vec![],
            501,
            9,
            &[],
        )
        .unwrap_err();
        assert!(e.contains("system program"), "{e}");

        let me = p(300, 200, "earwig", "earwig", 300);
        let e = plan_from(
            &me,
            &[],
            |_| args(&["x"]),
            |_| Ok("/".into()),
            vec![],
            501,
            300,
            &[],
        )
        .unwrap_err();
        assert!(e.contains("earwig itself"), "{e}");

        // The wrapper that would be restarted runs earwig.
        let app = p(302, 301, "python3", "python s.py", 301);
        let wrap = p(301, 200, "uv", "uv run s.py", 301);
        let e = plan_from(
            &app,
            &[wrap],
            |_| args(&["x"]),
            |_| Ok("/".into()),
            vec![],
            501,
            9,
            &[301],
        )
        .unwrap_err();
        assert!(e.contains("restarting it would stop earwig"), "{e}");

        let app = p(300, 200, "python3", "python s.py", 300);
        let e = plan_from(
            &app,
            &[],
            |_| Err("not readable".into()),
            |_| Ok("/".into()),
            vec![],
            501,
            9,
            &[],
        )
        .unwrap_err();
        assert!(
            e.contains("cannot read how python3 (300) was started"),
            "{e}"
        );
        let e = plan_from(
            &app,
            &[],
            |_| args(&[]),
            |_| Ok("/".into()),
            vec![],
            501,
            9,
            &[],
        )
        .unwrap_err();
        assert!(e.contains("no arguments"), "{e}");
        let e = plan_from(
            &app,
            &[],
            |_| args(&["x"]),
            |_| Err("gone".into()),
            vec![],
            501,
            9,
            &[],
        )
        .unwrap_err();
        assert!(e.contains("working directory"), "{e}");
        let mut init = app.clone();
        init.pid = 1;
        assert!(check_allowed(&init, 501, 9, &[]).is_err());
    }

    #[test]
    fn orphan_warning_and_existing_unbuffered() {
        let app = p(300, 1, "node", "node server.js", 300);
        let plan = plan_from(
            &app,
            &[],
            |_| {
                Ok(ProcArgs {
                    exec_path: "/opt/homebrew/bin/node".into(),
                    argv: vec!["node".into(), "server.js".into()],
                    env: vec![],
                })
            },
            |_| Ok("/srv".into()),
            vec![3000],
            501,
            9,
            &[],
        )
        .unwrap();
        assert!(plan.warnings[0].contains("launchd"));
        assert!(plan.env_added.is_empty());
        assert!(
            added_env(
                &["/usr/bin/python3"],
                &[("PYTHONUNBUFFERED".into(), "0".into())]
            )
            .is_empty()
        );
    }

    #[test]
    fn quoting_and_shells() {
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("--port=8000"), "--port=8000");
        assert_eq!(shell_quote(""), "''");
        assert!(is_interactive_shell(&p(1, 0, "zsh", "-zsh", 1)));
        assert!(is_interactive_shell(&p(
            1,
            0,
            "bash",
            "/bin/bash --login",
            1
        )));
        assert!(!is_interactive_shell(&p(1, 0, "sh", "sh -c vite", 1)));
        assert!(!is_interactive_shell(&p(1, 0, "node", "node x", 1)));
    }
}
