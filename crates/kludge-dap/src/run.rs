//! Run a launch entry without the debugger (VS Code's "Run Without
//! Debugging"): the program a `[[launch]]` entry would debug, run as a
//! plain process - no adapter - with the entry's `cwd`, env and
//! `pre_launch`. Its stdout / stderr come back as `DapEvent::Output`
//! lines (and into the trace, so the editor's console shows them like a
//! debuggee's), then `DapEvent::Exited`.
//!
//! [`run_command`] maps the entry to a command per adapter (pure);
//! [`DapManager::run`] spawns it on the manager's runtime. A run never
//! touches the manager's debug-session slot.

use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc;

use crate::config::{LaunchConfig, LaunchRequest};
use crate::manager::{
    DapEvent, DapManager, debugpy_python_for, emit_output, launch_python_in_cwd, run_pre_launch,
    session_var, which_in,
};
use crate::server;

/// What a run spawns: `program args` in `cwd` with `env` on top of the
/// server's (a value overrides, an empty value unsets - see
/// `server::apply_env`), after `pre_launch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub pre_launch: Option<String>,
}

impl RunSpec {
    /// The command as a shell would read it: `program args`, an argument
    /// with a space or a quote (or an empty one) single-quoted.
    pub fn display(&self) -> String {
        std::iter::once(&self.program)
            .chain(self.args.iter())
            .map(|a| shell_quote(a))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn shell_quote(a: &str) -> String {
    if !a.is_empty() && !a.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"') {
        return a.to_string();
    }
    format!("'{}'", a.replace('\'', r"'\''"))
}

/// The command `launch` runs without the debugger (the table in the
/// crate's CLAUDE.md, "Run without the debugger"); `Err` names why there
/// is nothing to run (an attach, no program).
pub fn run_command(launch: &LaunchConfig) -> Result<RunSpec, String> {
    run_command_with(launch, &debugpy_python_for)
}

/// [`run_command`] with debugpy's interpreter lookup injected (it probes
/// interpreters on this machine; a test hands it a fixed answer).
fn run_command_with(
    launch: &LaunchConfig,
    debugpy_python: &dyn Fn(&LaunchConfig) -> Option<String>,
) -> Result<RunSpec, String> {
    if launch.request == LaunchRequest::Attach {
        return Err("an attach has nothing to run".into());
    }
    let extra_str = |key: &str| {
        launch
            .extra
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let program = launch.program.clone();
    let args = launch.args.clone();
    let no_program = || "nothing to run: no program".to_string();
    // The session's child env, then the launch's own (more specific,
    // wins: applied later). A HashMap: sorted, so the order is stable.
    let mut env = launch.extra_env.clone();
    let mut own: Vec<(String, String)> = launch
        .env
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    own.sort();
    env.extend(own);
    let (program, args) = match launch.adapter.as_str() {
        "debugpy" => {
            let python = launch_python_in_cwd(launch)
                .or_else(|| debugpy_python(launch))
                .or_else(|| {
                    let path = session_var(&launch.extra_env, "PATH").unwrap_or_default();
                    which_in(&path, "python3").map(|p| p.display().to_string())
                })
                .unwrap_or_else(|| "python3".into());
            let argv = if let Some(module) = extra_str("module") {
                let mut v = vec!["-m".to_string(), module];
                v.extend(args);
                v
            } else if let Some(code) = extra_str("code") {
                vec!["-c".to_string(), code]
            } else if !program.is_empty() {
                let mut v = vec![program];
                v.extend(args);
                v
            } else {
                return Err("nothing to run: no program, module or code".into());
            };
            // Pipes, not a tty: Python would block-buffer and the logs
            // would arrive at exit.
            if !env.iter().any(|(k, _)| k == "PYTHONUNBUFFERED") {
                env.push(("PYTHONUNBUFFERED".into(), "1".into()));
            }
            (python, argv)
        }
        "js-debug" => {
            if let Some(command) = extra_str("command") {
                ("sh".to_string(), vec!["-c".to_string(), command])
            } else {
                let runtime = extra_str("runtimeExecutable");
                let runtime_args: Vec<String> = launch
                    .extra
                    .get("runtimeArgs")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                if program.is_empty() && runtime.is_none() && runtime_args.is_empty() {
                    return Err("nothing to run: no program, runtimeExecutable or command".into());
                }
                let mut argv = runtime_args;
                if !program.is_empty() {
                    argv.push(program);
                }
                argv.extend(args);
                (runtime.unwrap_or_else(|| "node".into()), argv)
            }
        }
        "delve" => {
            if program.is_empty() {
                return Err(no_program());
            }
            match extra_str("mode").as_deref() {
                Some("exec") => (program, args),
                Some("test") => {
                    let mut argv = vec!["test".to_string(), program];
                    if !args.is_empty() {
                        argv.push("-args".into());
                        argv.extend(args);
                    }
                    ("go".to_string(), argv)
                }
                _ => {
                    let mut argv = vec!["run".to_string(), program];
                    argv.extend(args);
                    ("go".to_string(), argv)
                }
            }
        }
        // lldb-dap / lldb-vscode / codelldb / anything else: the program
        // is the binary.
        _ => {
            if program.is_empty() {
                return Err(no_program());
            }
            (program, args)
        }
    };
    Ok(RunSpec {
        program,
        args,
        cwd: launch.cwd.clone(),
        env,
        pre_launch: launch.pre_launch.clone(),
    })
}

/// A running [`DapManager::run`]: stops it. Dropping it stops it too.
#[derive(Debug, Clone)]
pub struct RunHandle {
    kill: mpsc::UnboundedSender<()>,
}

impl RunHandle {
    /// Kill the run (its process group); `Exited` still follows.
    pub fn kill(&self) {
        let _ = self.kill.send(());
    }
}

/// How long the pipes may stay open after the process exited (a
/// grandchild that kept them) before their readers are dropped.
const PIPE_DRAIN: Duration = Duration::from_secs(2);

impl DapManager {
    /// Run `launch` without the debugger ([`run_command`]; its `Err` as
    /// is): `pre_launch`, then the program, its output as
    /// `DapEvent::Output` lines (stdout / stderr), then `Exited(code)`
    /// (`-1` when killed), or `Terminated` when it never started. Only
    /// those three are sent. The debug-session slot is left alone.
    pub fn run(
        &self,
        launch: LaunchConfig,
    ) -> Result<(RunHandle, std_mpsc::Receiver<DapEvent>), String> {
        let spec = run_command(&launch)?;
        let trace = self.trace();
        trace.log_debug(&format!(
            "run start | name={} adapter={} command={} cwd={:?}",
            launch.name,
            launch.adapter,
            spec.display(),
            spec.cwd
        ));
        let (tx, rx) = std_mpsc::channel::<DapEvent>();
        let (kill_tx, kill_rx) = mpsc::unbounded_channel::<()>();
        let rt = self.runtime().clone();
        let _guard = rt.enter();
        rt.spawn(run_task(spec, tx, trace, kill_rx));
        Ok((RunHandle { kill: kill_tx }, rx))
    }
}

async fn run_task(
    spec: RunSpec,
    tx: std_mpsc::Sender<DapEvent>,
    trace: crate::trace::DapTrace,
    mut kill_rx: mpsc::UnboundedReceiver<()>,
) {
    let cwd = spec.cwd.as_deref().map(Path::new);
    if let Some(cmd) = spec.pre_launch.as_deref()
        && !run_pre_launch(cmd, cwd, &spec.env, &tx, &trace, "run").await
    {
        return;
    }
    emit_output(&tx, &trace, "stdout", format!("run: $ {}", spec.display()));
    if let Some(dir) = &spec.cwd {
        emit_output(&tx, &trace, "stdout", format!("run: in {dir}"));
    }
    let mut cmd = tokio::process::Command::new(&spec.program);
    server::apply_env(cmd.as_std_mut(), &spec.env);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    // Its own session (as the adapters get, `server::spawn_adapter`): no
    // controlling tty to steal, and one process group to kill.
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            // SAFETY: setsid is async-signal-safe.
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let started = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            trace.log_debug(&format!("run spawn {} failed: {e}", spec.program));
            emit_output(
                &tx,
                &trace,
                "stderr",
                format!("run: spawn {}: {e}", spec.program),
            );
            let _ = tx.send(DapEvent::Terminated);
            return;
        }
    };
    let readers: Vec<_> = [
        child.stdout.take().map(|p| pump(p, "stdout", &tx, &trace)),
        child.stderr.take().map(|p| pump(p, "stderr", &tx, &trace)),
    ]
    .into_iter()
    .flatten()
    .collect();
    // A kill, or the handle dropped (`recv` -> None), stops it.
    let waited = tokio::select! {
        status = child.wait() => Some(status),
        _ = kill_rx.recv() => None,
    };
    let status = match waited {
        Some(status) => status,
        None => {
            kill_group(&child);
            let _ = child.start_kill();
            child.wait().await
        }
    };
    let aborts: Vec<_> = readers.iter().map(|h| h.abort_handle()).collect();
    let drained = tokio::time::timeout(PIPE_DRAIN, async {
        for h in readers {
            let _ = h.await;
        }
    })
    .await;
    if drained.is_err() {
        for a in aborts {
            a.abort();
        }
    }
    let secs = started.elapsed().as_secs_f64();
    let code = status.ok().and_then(|s| s.code());
    let line = match code {
        Some(c) => format!("run: exited {c} in {secs:.1}s"),
        None => format!("run: killed in {secs:.1}s"),
    };
    trace.log_debug(&line);
    emit_output(&tx, &trace, "stdout", line);
    let _ = tx.send(DapEvent::Exited(code.map_or(-1, i64::from)));
}

/// SIGKILL the run's process group (it is a session leader, so its pid
/// is the group's): a shell's children go with it. The child is not yet
/// reaped, so the pid is still ours.
#[cfg(unix)]
fn kill_group(child: &tokio::process::Child) {
    if let Some(pid) = child.id() {
        // SAFETY: plain kill(2) on our own unreaped child's group.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_group(_child: &tokio::process::Child) {}

/// Read `pipe` line by line (a last line without its newline too, bytes
/// that are not UTF-8 replaced), each line one Output event of
/// `category`, logged to the trace.
fn pump<R: AsyncRead + Unpin + Send + 'static>(
    pipe: R,
    category: &'static str,
    tx: &std_mpsc::Sender<DapEvent>,
    trace: &crate::trace::DapTrace,
) -> tokio::task::JoinHandle<()> {
    let tx = tx.clone();
    let trace = trace.clone();
    tokio::spawn(async move {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if buf.ends_with(b"\n") {
                        buf.pop();
                        if buf.ends_with(b"\r") {
                            buf.pop();
                        }
                    }
                    let text = format!("{}\n", String::from_utf8_lossy(&buf));
                    emit_output(&tx, &trace, category, text);
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn launch(adapter: &str, program: &str) -> LaunchConfig {
        LaunchConfig {
            name: "t".into(),
            adapter: adapter.into(),
            program: program.into(),
            request: Default::default(),
            args: Vec::new(),
            cwd: None,
            env: HashMap::new(),
            extra: HashMap::new(),
            adapter_command: None,
            adapter_args: None,
            pre_launch: None,
            extra_env: Vec::new(),
            source: Default::default(),
        }
    }

    fn extra(l: &mut LaunchConfig, key: &str, v: toml::Value) {
        l.extra.insert(key.into(), v);
    }

    fn s(v: &str) -> toml::Value {
        toml::Value::String(v.into())
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// debugpy's interpreter lookup answering nothing / a fixed path.
    fn none(_: &LaunchConfig) -> Option<String> {
        None
    }

    fn adapter_py(_: &LaunchConfig) -> Option<String> {
        Some("/adapter/python".into())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kludge-run-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn executable(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn debugpy_runs_the_program_with_its_args() {
        let mut l = launch("debugpy", "app.py");
        l.args = strs(&["--port", "8000"]);
        l.cwd = Some("/proj".into());
        l.pre_launch = Some("make".into());
        extra(&mut l, "python", s("/venv/bin/python"));
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.program, "/venv/bin/python");
        assert_eq!(spec.args, strs(&["app.py", "--port", "8000"]));
        assert_eq!(spec.cwd.as_deref(), Some("/proj"));
        assert_eq!(spec.pre_launch.as_deref(), Some("make"));
    }

    #[test]
    fn debugpy_module_and_code() {
        let mut l = launch("debugpy", "");
        l.args = strs(&["run"]);
        extra(&mut l, "python", s("py"));
        extra(&mut l, "module", s("flask"));
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.args, strs(&["-m", "flask", "run"]));
        let mut l = launch("debugpy", "");
        extra(&mut l, "python", s("py"));
        extra(&mut l, "code", s("print(1)"));
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.args, strs(&["-c", "print(1)"]));
        let l = launch("debugpy", "");
        assert_eq!(
            run_command_with(&l, &none).unwrap_err(),
            "nothing to run: no program, module or code"
        );
    }

    #[test]
    fn a_relative_python_is_joined_onto_the_cwd() {
        let mut l = launch("debugpy", "app.py");
        l.cwd = Some("/proj".into());
        extra(&mut l, "python", s(".venv/bin/python"));
        let spec = run_command_with(&l, &adapter_py).unwrap();
        assert_eq!(spec.program, "/proj/.venv/bin/python");
        // A bare name is looked up on PATH by the spawn, not joined.
        extra(&mut l, "python", s("python3.12"));
        assert_eq!(run_command_with(&l, &none).unwrap().program, "python3.12");
    }

    #[cfg(unix)]
    #[test]
    fn the_interpreter_falls_back_adapter_then_path_then_bare() {
        let dir = temp_dir("interp");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        executable(&bin.join("python3"), "#!/bin/sh\n");
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let mut l = launch("debugpy", "app.py");
        l.extra_env = vec![("PATH".into(), bin.display().to_string())];
        // The adapter's interpreter first.
        assert_eq!(
            run_command_with(&l, &adapter_py).unwrap().program,
            "/adapter/python"
        );
        // Then python3 on the session's PATH.
        assert_eq!(
            run_command_with(&l, &none).unwrap().program,
            bin.join("python3").display().to_string()
        );
        // Then the bare name.
        l.extra_env = vec![("PATH".into(), empty.display().to_string())];
        assert_eq!(run_command_with(&l, &none).unwrap().program, "python3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pythonunbuffered_is_added_unless_set() {
        let mut l = launch("debugpy", "app.py");
        extra(&mut l, "python", s("py"));
        let spec = run_command_with(&l, &none).unwrap();
        assert!(spec.env.contains(&("PYTHONUNBUFFERED".into(), "1".into())));
        l.env.insert("PYTHONUNBUFFERED".into(), "0".into());
        let spec = run_command_with(&l, &none).unwrap();
        let set: Vec<_> = spec
            .env
            .iter()
            .filter(|(k, _)| k == "PYTHONUNBUFFERED")
            .collect();
        assert_eq!(
            set,
            vec![&("PYTHONUNBUFFERED".to_string(), "0".to_string())]
        );
        l.env.clear();
        l.extra_env = vec![("PYTHONUNBUFFERED".into(), String::new())];
        let spec = run_command_with(&l, &none).unwrap();
        let set: Vec<_> = spec
            .env
            .iter()
            .filter(|(k, _)| k == "PYTHONUNBUFFERED")
            .collect();
        assert_eq!(set, vec![&("PYTHONUNBUFFERED".to_string(), String::new())]);
        // Not for another adapter.
        let spec = run_command_with(&launch("lldb-dap", "a.out"), &none).unwrap();
        assert!(spec.env.is_empty());
    }

    #[test]
    fn the_session_env_comes_first_the_launch_env_after() {
        let mut l = launch("lldb-dap", "a.out");
        l.extra_env = vec![
            ("SHARED".into(), "profile".into()),
            ("GONE".into(), String::new()),
        ];
        l.env.insert("SHARED".into(), "launch".into());
        l.env.insert("A".into(), "1".into());
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(
            spec.env,
            vec![
                ("SHARED".to_string(), "profile".to_string()),
                ("GONE".to_string(), String::new()),
                ("A".to_string(), "1".to_string()),
                ("SHARED".to_string(), "launch".to_string()),
            ]
        );
    }

    #[test]
    fn js_debug_node_runtime_and_command() {
        let mut l = launch("js-debug", "index.js");
        l.args = strs(&["--x"]);
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.program, "node");
        assert_eq!(spec.args, strs(&["index.js", "--x"]));
        extra(&mut l, "runtimeExecutable", s("npm"));
        extra(
            &mut l,
            "runtimeArgs",
            toml::Value::Array(vec![s("run"), s("dev")]),
        );
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.program, "npm");
        assert_eq!(spec.args, strs(&["run", "dev", "index.js", "--x"]));
        let mut l = launch("js-debug", "");
        extra(&mut l, "command", s("npm test"));
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.program, "sh");
        assert_eq!(spec.args, strs(&["-c", "npm test"]));
        assert!(run_command_with(&launch("js-debug", ""), &none).is_err());
    }

    #[test]
    fn delve_exec_test_and_run() {
        let mut l = launch("delve", "./cmd/app");
        l.args = strs(&["-v"]);
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.program, "go");
        assert_eq!(spec.args, strs(&["run", "./cmd/app", "-v"]));
        extra(&mut l, "mode", s("debug"));
        assert_eq!(
            run_command_with(&l, &none).unwrap().args,
            strs(&["run", "./cmd/app", "-v"])
        );
        extra(&mut l, "mode", s("test"));
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.args, strs(&["test", "./cmd/app", "-args", "-v"]));
        l.args.clear();
        assert_eq!(
            run_command_with(&l, &none).unwrap().args,
            strs(&["test", "./cmd/app"])
        );
        extra(&mut l, "mode", s("exec"));
        let spec = run_command_with(&l, &none).unwrap();
        assert_eq!(spec.program, "./cmd/app");
        assert!(spec.args.is_empty());
        assert!(run_command_with(&launch("delve", ""), &none).is_err());
    }

    #[test]
    fn lldb_and_others_run_the_program() {
        for adapter in ["lldb-dap", "lldb-vscode", "codelldb", "custom"] {
            let mut l = launch(adapter, "target/debug/app");
            l.args = strs(&["a b"]);
            let spec = run_command_with(&l, &none).unwrap();
            assert_eq!(spec.program, "target/debug/app");
            assert_eq!(spec.args, strs(&["a b"]));
            assert_eq!(spec.display(), "target/debug/app 'a b'");
            assert_eq!(
                run_command_with(&launch(adapter, ""), &none).unwrap_err(),
                "nothing to run: no program"
            );
        }
    }

    #[test]
    fn an_attach_has_nothing_to_run() {
        let mut l = launch("debugpy", "app.py");
        l.request = LaunchRequest::Attach;
        assert_eq!(
            run_command_with(&l, &none).unwrap_err(),
            "an attach has nothing to run"
        );
    }

    #[test]
    fn display_quotes_spaces_and_quotes() {
        let spec = RunSpec {
            program: "sh".into(),
            args: strs(&["-c", "echo 'hi'", "", "plain"]),
            cwd: None,
            env: Vec::new(),
            pre_launch: None,
        };
        assert_eq!(spec.display(), r"sh -c 'echo '\''hi'\''' '' plain");
    }

    /// A manager on a runtime of its own, trace off (the ring still runs).
    fn manager() -> (DapManager, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dap = DapManager::new(
            rt.handle().clone(),
            crate::config::DebugConfig::parse("trace = false").unwrap(),
        );
        (dap, rt)
    }

    /// Every event until (and including) `Exited` / `Terminated`; 60 s
    /// is a hang catcher only.
    fn until_end(rx: &std_mpsc::Receiver<DapEvent>) -> Vec<DapEvent> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut out = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ev = rx.recv_timeout(left).expect("the run never ended");
            let end = matches!(ev, DapEvent::Exited(_) | DapEvent::Terminated);
            out.push(ev);
            if end {
                return out;
            }
        }
    }

    fn outputs(events: &[DapEvent]) -> Vec<(String, String)> {
        events
            .iter()
            .filter_map(|e| match e {
                DapEvent::Output { category, text } => Some((category.clone(), text.clone())),
                _ => None,
            })
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_run_streams_both_pipes_and_exits_with_its_code() {
        let dir = temp_dir("stream");
        let script = dir.join("prog.sh");
        executable(
            &script,
            "#!/bin/sh\necho one\necho two\necho oops >&2\nprintf tail\nexit 3\n",
        );
        let (dap, _rt) = manager();
        let mut l = launch("lldb-dap", &script.display().to_string());
        l.cwd = Some(dir.display().to_string());
        let (_handle, rx) = dap.run(l).unwrap();
        let events = until_end(&rx);
        assert!(
            matches!(events.last(), Some(DapEvent::Exited(3))),
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .all(|e| matches!(e, DapEvent::Output { .. } | DapEvent::Exited(_))),
            "{events:?}"
        );
        let out = outputs(&events);
        assert_eq!(
            out[0],
            ("stdout".into(), format!("run: $ {}", script.display()))
        );
        assert_eq!(
            out[1],
            ("stdout".into(), format!("run: in {}", dir.display()))
        );
        let stdout: Vec<&str> = out
            .iter()
            .filter(|(c, _)| c == "stdout")
            .map(|(_, t)| t.as_str())
            .collect();
        let one = stdout.iter().position(|t| *t == "one\n").unwrap();
        let two = stdout.iter().position(|t| *t == "two\n").unwrap();
        assert!(one < two);
        assert!(stdout.contains(&"tail\n"), "{stdout:?}");
        assert!(out.contains(&("stderr".into(), "oops\n".into())), "{out:?}");
        let last = &out.last().unwrap().1;
        assert!(last.starts_with("run: exited 3 in "), "{last}");
        // The trace (the console's source) has the lines too.
        let trace = dap.trace().recent_lines(100).join("\n");
        assert!(trace.contains(".. stdout  one"), "{trace}");
        assert!(trace.contains(".. stderr  oops"), "{trace}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_pre_launch_stops_the_run() {
        let dir = temp_dir("pre");
        let script = dir.join("prog.sh");
        executable(&script, "#!/bin/sh\necho should-not-run\n");
        let (dap, _rt) = manager();
        let mut l = launch("lldb-dap", &script.display().to_string());
        l.pre_launch = Some("exit 2".into());
        let (_handle, rx) = dap.run(l).unwrap();
        let events = until_end(&rx);
        assert!(
            matches!(events.last(), Some(DapEvent::Terminated)),
            "{events:?}"
        );
        let out = outputs(&events);
        assert!(
            out.contains(&(
                "stderr".into(),
                "pre_launch failed (exit 2); aborting run".into()
            )),
            "{out:?}"
        );
        assert!(
            !out.iter().any(|(_, t)| t.contains("should-not-run")),
            "{out:?}"
        );
        assert!(!out.iter().any(|(_, t)| t.starts_with("run: $")), "{out:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_program_is_terminated() {
        let (dap, _rt) = manager();
        let l = launch("lldb-dap", "/nonexistent/kludge-run-prog");
        let (_handle, rx) = dap.run(l).unwrap();
        let events = until_end(&rx);
        assert!(
            matches!(events.last(), Some(DapEvent::Terminated)),
            "{events:?}"
        );
        let out = outputs(&events);
        assert!(
            out.iter()
                .any(|(c, t)| c == "stderr" && t.starts_with("run: spawn /nonexistent/")),
            "{out:?}"
        );
    }

    #[test]
    fn kill_stops_a_run_and_exited_follows() {
        let (dap, _rt) = manager();
        let mut l = launch("lldb-dap", "sleep");
        l.args = strs(&["30"]);
        let (handle, rx) = dap.run(l).unwrap();
        // Wait until it is spawned (the command line is out).
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left).expect("the run never started") {
                DapEvent::Output { text, .. } if text.starts_with("run: $") => break,
                _ => {}
            }
        }
        handle.kill();
        let events = until_end(&rx);
        assert!(
            matches!(events.last(), Some(DapEvent::Exited(-1))),
            "{events:?}"
        );
        let out = outputs(&events);
        assert!(
            out.last().unwrap().1.starts_with("run: killed in "),
            "{out:?}"
        );
        // The debug-session slot was never touched.
        assert!(dap.current().is_none());
    }
}
