//! Rewrites of an app's commands at plan time (the stored commands are
//! never touched): `uv run` never syncs, a debugpy command runs with
//! frozen modules off and, when the venv has debugpy, without uv's
//! overlay; a Python run command gives a debug command when the app has
//! none; `--debug-wait` makes debugpy wait for the client and node
//! break on the first line.

use std::path::Path;

use crate::model::DebugKind;

/// The address a derived debugpy command listens on.
pub const LISTEN: &str = "127.0.0.1:{debug_port}";

/// Tools a Python app runs that `python -m <tool>` starts the same way.
const TOOLS: [&str; 5] = ["streamlit", "uvicorn", "gunicorn", "flask", "fastapi"];

fn file_name(t: &str) -> &str {
    Path::new(t)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(t)
}

/// Whether `t` names a Python interpreter (`python`, `python3`,
/// `python3.12`, a path to one).
pub fn is_python(t: &str) -> bool {
    let n = file_name(t);
    n == "python" || n == "python3" || n.starts_with("python3.")
}

/// Whether `argv` starts with `uv run`.
pub fn is_uv_run(argv: &[String]) -> bool {
    argv.len() >= 2 && file_name(&argv[0]) == "uv" && argv[1] == "run"
}

/// Whether `argv` is a `uv run` that syncs the project's venv first
/// (making it when there is none): not with `--no-sync`, which uses
/// the venv as it is and makes an empty one when there is none
/// (`uv help run`; `--frozen` / `--locked` still sync).
pub fn uv_syncs(argv: &[String]) -> bool {
    is_uv_run(argv) && !argv.iter().any(|t| t == "--no-sync")
}

/// `uv run …` → `uv run --no-sync …` (uv would otherwise sync the
/// project's venv against the index before every start); nothing when
/// the argv is not `uv run` or already says `--no-sync`.
pub fn no_sync(argv: &mut Vec<String>) {
    if is_uv_run(argv) && !argv.iter().any(|t| t == "--no-sync") {
        argv.insert(2, "--no-sync".into());
    }
}

/// Where the Python interpreter token is.
pub fn python_index(argv: &[String]) -> Option<usize> {
    argv.iter().position(|t| is_python(t))
}

/// Whether `argv` runs debugpy (`-m debugpy`).
pub fn runs_debugpy(argv: &[String]) -> bool {
    argv.windows(2).any(|w| w[0] == "-m" && w[1] == "debugpy")
}

/// Whether a `uv run` prefix asks uv for debugpy (`--with debugpy`).
pub fn uv_with_debugpy(argv: &[String]) -> bool {
    if !is_uv_run(argv) {
        return false;
    }
    let end = python_index(argv).unwrap_or(argv.len());
    let pre = &argv[..end];
    pre.windows(2)
        .any(|w| w[0] == "--with" && w[1].split(',').any(|p| p.trim() == "debugpy"))
        || pre.iter().any(|t| {
            t.strip_prefix("--with=")
                .is_some_and(|v| v.split(',').any(|p| p.trim() == "debugpy"))
        })
}

/// `python … -m debugpy` → `python -Xfrozen_modules=off … -m debugpy`
/// (debugpy warns that frozen stdlib modules may miss breakpoints;
/// Pythons before 3.11 ignore an unknown `-X`).
pub fn frozen_off(argv: &mut Vec<String>) {
    if !runs_debugpy(argv) || argv.iter().any(|t| t.starts_with("-Xfrozen_modules")) {
        return;
    }
    if let Some(i) = python_index(argv) {
        argv.insert(i + 1, "-Xfrozen_modules=off".into());
    }
}

/// `uv run … --with debugpy python …` → `python …`, for a venv that
/// has debugpy already (it is applied, so `python` is the venv's).
pub fn drop_uv_prefix(argv: &mut Vec<String>) -> bool {
    if !uv_with_debugpy(argv) {
        return false;
    }
    match python_index(argv) {
        Some(i) => {
            argv.drain(..i);
            true
        }
        None => false,
    }
}

/// `--listen <addr>` → `--listen <addr> --wait-for-client`.
pub fn wait_for_client(argv: &mut Vec<String>) {
    if argv.iter().any(|t| t == "--wait-for-client") {
        return;
    }
    if let Some(i) = argv.iter().position(|t| t == "--listen")
        && i + 1 < argv.len()
    {
        argv.insert(i + 2, "--wait-for-client".into());
    }
}

/// `--inspect` / `--inspect=<addr>` → `--inspect-brk…`, token by token
/// (an argv token, or each word of a `NODE_OPTIONS` value).
pub fn inspect_brk(s: &str) -> String {
    let one = |t: &str| -> String {
        if t == "--inspect" {
            "--inspect-brk".into()
        } else if let Some(rest) = t.strip_prefix("--inspect=") {
            format!("--inspect-brk={rest}")
        } else {
            t.to_string()
        }
    };
    if s.contains(char::is_whitespace) {
        s.split(' ').map(one).collect::<Vec<_>>().join(" ")
    } else {
        one(s)
    }
}

/// The adapter a stored debug command speaks, for an app whose debug
/// kind is not set: debugpy for `-m debugpy`, node for `--inspect`.
pub fn infer_kind(argv: &[String]) -> DebugKind {
    if runs_debugpy(argv) {
        DebugKind::Debugpy
    } else if argv
        .iter()
        .any(|t| t.split(' ').any(|w| w.starts_with("--inspect")) || t.contains("=--inspect"))
    {
        DebugKind::Node
    } else {
        DebugKind::None
    }
}

/// A debugpy command from a Python run command, for an app with no
/// debug command (leading `KEY=value` tokens and a `uv run [flags]`
/// prefix are kept):
/// - `python [opts] X.py …` → `python [opts] -m debugpy --listen <a> X.py …`
/// - `python [opts] -m m …` → `python [opts] -m debugpy --listen <a> -m m …`
/// - `streamlit|uvicorn|gunicorn|flask|fastapi …` →
///   `python -m debugpy --listen <a> -m <tool> …`
///
/// `None` when the command is none of these.
pub fn derive_debugpy(run: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < run.len()
        && run[i]
            .split_once('=')
            .is_some_and(|(k, _)| !k.is_empty() && crate::envfile::is_valid_key(k))
    {
        i += 1;
    }
    let mut out: Vec<String> = run[..i].to_vec();
    let rest = &run[i..];
    let cmd_at = if is_uv_run(rest) {
        // The command is the first token after `run` that is Python or
        // a known tool; everything before it is uv's.
        let at = rest
            .iter()
            .skip(2)
            .position(|t| is_python(t) || TOOLS.contains(&file_name(t)))?
            + 2;
        out.extend(rest[..at].iter().cloned());
        at
    } else {
        0
    };
    let cmd = &rest[cmd_at..];
    let first = cmd.first()?;
    let listen = ["-m", "debugpy", "--listen", LISTEN].map(String::from);
    if is_python(first) {
        out.push(first.clone());
        // Interpreter options stay before `-m debugpy`.
        let mut j = 1;
        while j < cmd.len() && cmd[j].starts_with('-') && cmd[j] != "-m" && cmd[j] != "-c" {
            if (cmd[j] == "-X" || cmd[j] == "-W") && j + 1 < cmd.len() {
                j += 1;
            }
            j += 1;
        }
        out.extend(cmd[1..j].iter().cloned());
        let tail = &cmd[j..];
        match tail.first().map(String::as_str) {
            Some("-m") if tail.len() >= 2 => {}
            Some(t) if t.ends_with(".py") => {}
            _ => return None,
        }
        out.extend(listen);
        out.extend(tail.iter().cloned());
        return Some(out);
    }
    let tool = file_name(first);
    if TOOLS.contains(&tool) {
        out.push("python".into());
        out.extend(listen);
        out.push("-m".into());
        out.push(tool.into());
        out.extend(cmd[1..].iter().cloned());
        return Some(out);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        crate::model::shell_split(s)
    }

    #[test]
    fn uv_run_gets_no_sync_once() {
        let mut a = v("uv run uvicorn app:app");
        no_sync(&mut a);
        assert_eq!(a, v("uv run --no-sync uvicorn app:app"));
        no_sync(&mut a);
        assert_eq!(a, v("uv run --no-sync uvicorn app:app"));
        let mut b = v("uv run --frozen --no-sync python x.py");
        no_sync(&mut b);
        assert_eq!(b, v("uv run --frozen --no-sync python x.py"));
        let mut c = v("python uv run");
        no_sync(&mut c);
        assert_eq!(c, v("python uv run"));
        let mut d = v("/opt/bin/uv run pytest");
        no_sync(&mut d);
        assert_eq!(d, v("/opt/bin/uv run --no-sync pytest"));
    }

    #[test]
    fn debugpy_commands_get_frozen_off_and_lose_uv_when_the_venv_has_it() {
        let detected = v(
            "uv run --no-sync --with debugpy python -m debugpy --listen 127.0.0.1:{debug_port} -m uvicorn a:app",
        );
        let mut a = detected.clone();
        frozen_off(&mut a);
        assert_eq!(
            a,
            v(
                "uv run --no-sync --with debugpy python -Xfrozen_modules=off -m debugpy --listen 127.0.0.1:{debug_port} -m uvicorn a:app"
            )
        );
        frozen_off(&mut a);
        assert_eq!(a.iter().filter(|t| t.starts_with("-Xfrozen")).count(), 1);
        assert!(uv_with_debugpy(&a));
        assert!(drop_uv_prefix(&mut a));
        assert_eq!(
            a,
            v(
                "python -Xfrozen_modules=off -m debugpy --listen 127.0.0.1:{debug_port} -m uvicorn a:app"
            )
        );
        assert!(!drop_uv_prefix(&mut a), "nothing left to drop");
        // `--with=debugpy,x` counts; a uv run without it is kept.
        assert!(uv_with_debugpy(&v(
            "uv run --with=rich,debugpy python -m debugpy"
        )));
        let mut b = v("uv run python -m debugpy --listen 1 x.py");
        assert!(!drop_uv_prefix(&mut b));
        // Not debugpy: untouched.
        let mut c = v("python x.py");
        frozen_off(&mut c);
        assert_eq!(c, v("python x.py"));
    }

    #[test]
    fn wait_flags_for_debugpy_and_node() {
        let mut a = v("python -m debugpy --listen 127.0.0.1:5678 x.py");
        wait_for_client(&mut a);
        assert_eq!(
            a,
            v("python -m debugpy --listen 127.0.0.1:5678 --wait-for-client x.py")
        );
        wait_for_client(&mut a);
        assert_eq!(a.iter().filter(|t| *t == "--wait-for-client").count(), 1);
        assert_eq!(
            inspect_brk("--inspect=127.0.0.1:9229"),
            "--inspect-brk=127.0.0.1:9229"
        );
        assert_eq!(inspect_brk("--inspect"), "--inspect-brk");
        assert_eq!(
            inspect_brk("--max-old-space-size=4096 --inspect=127.0.0.1:9229"),
            "--max-old-space-size=4096 --inspect-brk=127.0.0.1:9229"
        );
        assert_eq!(inspect_brk("--inspect-brk=1"), "--inspect-brk=1");
        assert_eq!(inspect_brk("src/index.js"), "src/index.js");
    }

    #[test]
    fn a_python_run_command_gives_a_debugpy_command() {
        let d = |s: &str| derive_debugpy(&v(s)).map(|a| crate::model::shell_join(&a));
        let l = "--listen 127.0.0.1:{debug_port}";
        assert_eq!(
            d("python server.py --port 8000").unwrap(),
            format!("python -m debugpy {l} server.py --port 8000")
        );
        assert_eq!(
            d("python3 -u -X dev -m app.main").unwrap(),
            format!("python3 -u -X dev -m debugpy {l} -m app.main")
        );
        assert_eq!(
            d("uv run --project x python main.py").unwrap(),
            format!("uv run --project x python -m debugpy {l} main.py")
        );
        assert_eq!(
            d("uv run streamlit run ui.py").unwrap(),
            format!("uv run python -m debugpy {l} -m streamlit run ui.py")
        );
        assert_eq!(
            d("streamlit run x.py --server.port 8501").unwrap(),
            format!("python -m debugpy {l} -m streamlit run x.py --server.port 8501")
        );
        for tool in ["uvicorn", "gunicorn", "flask", "fastapi"] {
            assert_eq!(
                d(&format!("{tool} a:b --port 1")).unwrap(),
                format!("python -m debugpy {l} -m {tool} a:b --port 1")
            );
        }
        assert_eq!(
            d("DEBUG=1 python x.py").unwrap(),
            format!("DEBUG=1 python -m debugpy {l} x.py")
        );
        assert_eq!(d("python -c 'print(1)'"), None);
        assert_eq!(d("python"), None);
        assert_eq!(d("sh -c true"), None);
        assert_eq!(d("node index.js"), None);
        assert_eq!(d("uv run pytest"), None);
        assert_eq!(d(""), None);
    }

    #[test]
    fn the_adapter_is_inferred_from_the_command() {
        assert_eq!(
            infer_kind(&v("python -m debugpy --listen 1 x.py")),
            DebugKind::Debugpy
        );
        assert_eq!(infer_kind(&v("node --inspect=1 x.js")), DebugKind::Node);
        assert_eq!(
            infer_kind(&v("NODE_OPTIONS=--inspect=1 pnpm dev")),
            DebugKind::Node
        );
        assert_eq!(infer_kind(&v("python x.py")), DebugKind::None);
    }
}
