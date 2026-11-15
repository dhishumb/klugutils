//! Language servers run behind the frame path (8.2): on macOS a server is
//! spawned through `/usr/sbin/taskpolicy -c utility`, which execs it in
//! place (same pid, same stdio) at the `UTILITY` class, and its children
//! (rust-analyzer's `cargo check`, pyright's node workers) inherit the
//! clamp. Ten busy default-class processes put the editor's key-to-frame
//! p95 at ~88 ms; clamped, ~5 ms. Slower diagnostics on a busy machine is
//! the accepted price.
//!
//! The binary is resolved on `PATH` first, as `Command::new` would: a
//! server that is not there is spawned unwrapped, so its failure is the
//! one it always was (`<server> not on PATH`). Off macOS, without
//! `taskpolicy`, before `main` turns it on (a test binary) or with
//! `KLUDGE_QOS=off` (`kludge_tab_api::qos::enabled`, which `main` passes
//! to [`set_background_qos`]): no change. Only language servers - DAP
//! adapters, the shell, `!` commands and ACP agents are not clamped.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// macOS's tool for running a program at a given QoS class.
pub(crate) const TASKPOLICY: &str = "/usr/sbin/taskpolicy";

static BACKGROUND_QOS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Spawn language servers at the background class from now on (`main`
/// passes `kludge_tab_api::qos::enabled()`; the first call wins). A test
/// binary never calls it, so its servers spawn as they always did.
pub fn set_background_qos(on: bool) {
    let _ = BACKGROUND_QOS.set(on);
}

/// The program and arguments a server is spawned with: `taskpolicy -c
/// utility <resolved> <args>` when `taskpolicy` is given (macOS, the tool
/// present, the switch on) and the binary resolved; else as asked.
pub(crate) fn server_argv(
    program: &str,
    args: &[&str],
    resolved: Option<&Path>,
    taskpolicy: Option<&Path>,
) -> (OsString, Vec<OsString>) {
    match (taskpolicy, resolved) {
        (Some(tp), Some(bin)) => {
            let mut argv: Vec<OsString> = vec!["-c".into(), "utility".into(), bin.into()];
            argv.extend(args.iter().map(OsString::from));
            (tp.into(), argv)
        }
        _ => (program.into(), args.iter().map(OsString::from).collect()),
    }
}

/// `program` found on `path` the way `execvp` finds it: a name with a
/// `/` is taken as it is (when absolute and executable; a relative one
/// is left to the spawn), else the first executable file of that name
/// in a `PATH` directory. `None` when there is none.
pub(crate) fn resolve_on_path(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if program.contains('/') {
        let p = Path::new(program);
        return (p.is_absolute() && is_executable(p)).then(|| p.to_path_buf());
    }
    std::env::split_paths(path?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(program))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// `taskpolicy` when this process clamps its language servers: macOS,
/// [`set_background_qos`] on, the tool present.
fn taskpolicy() -> Option<&'static Path> {
    if cfg!(target_os = "macos") && BACKGROUND_QOS.get() == Some(&true) {
        let tp = Path::new(TASKPOLICY);
        return tp.is_file().then_some(tp);
    }
    None
}

/// What this process spawns for `program args` ([`server_argv`] over the
/// live facts: the clamp, the process `PATH`).
pub(crate) fn launch(program: &str, args: &[&str]) -> (OsString, Vec<OsString>) {
    let tp = taskpolicy();
    let resolved = tp.and_then(|_| resolve_on_path(program, std::env::var_os("PATH").as_deref()));
    server_argv(program, args, resolved.as_deref(), tp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strs(v: &[OsString]) -> Vec<&str> {
        v.iter().map(|s| s.to_str().unwrap()).collect()
    }

    #[test]
    fn a_resolved_server_is_wrapped_and_keeps_its_args() {
        let (prog, args) = server_argv(
            "pyright-langserver",
            &["--stdio"],
            Some(Path::new("/opt/bin/pyright-langserver")),
            Some(Path::new(TASKPOLICY)),
        );
        assert_eq!(prog, OsString::from(TASKPOLICY));
        assert_eq!(
            strs(&args),
            ["-c", "utility", "/opt/bin/pyright-langserver", "--stdio"]
        );
    }

    #[test]
    fn no_taskpolicy_or_no_binary_spawns_as_asked() {
        let bin = Path::new("/opt/bin/gopls");
        for (resolved, tp) in [
            (Some(bin), None),
            (None, Some(Path::new(TASKPOLICY))),
            (None, None),
        ] {
            let (prog, args) = server_argv("gopls", &["serve"], resolved, tp);
            assert_eq!(prog, OsString::from("gopls"), "{resolved:?} {tp:?}");
            assert_eq!(strs(&args), ["serve"]);
        }
    }

    #[test]
    fn resolution_follows_path_order_and_skips_what_cannot_run() {
        let root = std::env::temp_dir().join(format!("kludge-lsp-qos-{}", std::process::id()));
        let (a, b, c) = (root.join("a"), root.join("b"), root.join("c"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        // `a` holds a non-executable file, `b` a directory of the name,
        // `c` the real one.
        std::fs::write(a.join("srv"), "").unwrap();
        std::fs::create_dir_all(b.join("srv")).unwrap();
        std::fs::write(c.join("srv"), "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(c.join("srv"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let path = std::env::join_paths([&a, &b, &c]).unwrap();
        assert_eq!(resolve_on_path("srv", Some(&path)), Some(c.join("srv")));
        assert_eq!(resolve_on_path("nope", Some(&path)), None);
        assert_eq!(resolve_on_path("srv", None), None);
        let abs = c.join("srv");
        assert_eq!(
            resolve_on_path(abs.to_str().unwrap(), None),
            Some(abs.clone())
        );
        assert_eq!(
            resolve_on_path("c/srv", Some(&path)),
            None,
            "relative: unwrapped"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_test_binary_does_not_clamp() {
        // Nothing calls `set_background_qos` in a test binary.
        assert_eq!(taskpolicy(), None);
        let (prog, args) = launch("rust-analyzer", &[]);
        assert_eq!(prog, OsString::from("rust-analyzer"));
        assert!(args.is_empty());
    }

    /// Through the wrapper the program runs in place - the pid the spawn
    /// returned, its stdio - at a lower priority than unwrapped (the
    /// default class is 31, `UTILITY` 20 in `ps -o pri`). The child
    /// reports its own pid and priority, so nothing waits on the clock.
    #[cfg(target_os = "macos")]
    #[test]
    fn taskpolicy_runs_the_program_in_place_and_lowered() {
        let tp = Path::new(TASKPOLICY);
        if !tp.is_file() {
            println!("skipped: no {TASKPOLICY}");
            return;
        }
        let script = "read line; echo \"$line $$ $(ps -o pri= -p $$)\"";
        let run = |wrapped: bool| {
            let resolved = resolve_on_path("sh", Some(OsStr::new("/bin"))).unwrap();
            let (prog, args) = server_argv(
                "/bin/sh",
                &["-c", script],
                Some(&resolved),
                wrapped.then_some(tp),
            );
            let mut child = std::process::Command::new(prog)
                .args(args)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let pid = child.id();
            use std::io::Write;
            child.stdin.take().unwrap().write_all(b"ping\n").unwrap();
            let out = child.wait_with_output().unwrap();
            let text = String::from_utf8(out.stdout).unwrap();
            let f: Vec<&str> = text.split_whitespace().collect();
            assert_eq!(f.len(), 3, "{text:?}");
            assert_eq!(f[0], "ping", "stdin and stdout are the spawn's");
            assert_eq!(f[1].parse::<u32>().unwrap(), pid, "exec'd in place");
            f[2].parse::<i32>().unwrap()
        };
        let (plain, clamped) = (run(false), run(true));
        assert!(clamped < plain, "clamped {clamped} vs plain {plain}");
    }
}
