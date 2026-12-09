//! Opening the configured editor on a project (after a debug launch,
//! or on `o` in the Run view).

use std::process::{Command, Stdio};

/// Start a GUI editor detached from the TUI (its own session, no
/// terminal), so it outlives issei and never draws on our screen.
pub fn open_detached(argv: &[String]) -> std::io::Result<()> {
    open_detached_in(argv, None)
}

/// [`open_detached`] with its working folder `dir` (the project root
/// when it opens a project).
pub fn open_detached_in(argv: &[String], dir: Option<&std::path::Path>) -> std::io::Result<()> {
    let (prog, args) = argv
        .split_first()
        .ok_or_else(|| std::io::Error::other("no editor configured"))?;
    let mut cmd = Command::new(prog);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid only.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            nix::unistd::setsid().map_err(std::io::Error::other)?;
            Ok(())
        });
    }
    cmd.spawn().map(|_| ())
}

/// Run a terminal editor to completion in the foreground (the caller
/// has suspended the TUI). Returns an error text on failure.
pub fn run_foreground(argv: &[String]) -> Option<String> {
    let (prog, args) = argv.split_first()?;
    match Command::new(prog).args(args).status() {
        Ok(s) if s.success() => None,
        Ok(s) => Some(format!("{prog} exited with {s}")),
        Err(e) => Some(format!("{prog}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_reports_failures() {
        assert_eq!(run_foreground(&["true".into()]), None);
        assert!(
            run_foreground(&["false".into()])
                .unwrap()
                .contains("exited")
        );
        assert!(
            run_foreground(&["no-such-editor-xyz".into()])
                .unwrap()
                .contains("no-such-editor")
        );
        assert!(
            run_foreground(&[]).is_none(),
            "nothing to run is not an error here"
        );
    }

    #[test]
    fn detached_spawn_returns_at_once() {
        let t0 = std::time::Instant::now();
        open_detached(&["sleep".into(), "2".into()]).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(1));
        assert!(open_detached(&[]).is_err());
    }
}
