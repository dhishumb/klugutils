//! A window started through a link into Plyterm.app is not Plyterm.
//!
//! macOS takes a process's bundle from the path it was exec'd by, not
//! from the file that path leads to. Since 3.20.0 `~/.local/bin/ply` is a
//! link to `Plyterm.app/Contents/MacOS/ply`, and a window exec'd through
//! the link has `~/.local/bin` as its main bundle: no bundle id, no
//! Info.plist, and a folder for an icon in the Dock and the ⌘Tab
//! switcher. Every window that followed plyd onto a new build re-executed
//! itself through the link it was started by (`follow`), and `ply -f`,
//! or `ply attach` run by Pluck, a script or a key, start that way too.
//! Only `open -a Plyterm` (the Dock, Spotlight, the installer's
//! relaunch, a `ply` typed in a terminal) went through the app's own path.
//!
//! So a window launch on macOS first re-executes itself, once, on the
//! file the link leads to when that file is in an app bundle: same pid,
//! arguments, environment and descriptors, before any thread or window
//! exists. Commands (`ply ls`, `ply run`, `ply focus-pane`, …) never do:
//! they make no window, and must stay as quick as they are.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Set on the re-executed process, and taken out of the environment
/// first thing there: at most one re-execution, whatever the paths say,
/// and nothing this window starts (plyd, every pane's shell) inherits it.
pub const ENV_REEXEC: &str = "PLY_BUNDLE_REEXEC";

/// Does `args` (without argv[0]) open a window, in this process or by
/// handing it to Plyterm.app: `ply` or `ply attach <name>`, with or
/// without `-f` first. The same rule `main` goes by.
pub fn is_window_launch<S: AsRef<OsStr>>(args: &[S]) -> bool {
    let mut it = args.iter().map(|a| a.as_ref());
    let mut first = it.next();
    if first.is_some_and(|a| a == "-f" || a == "--foreground") {
        first = it.next();
    }
    first.is_none_or(|a| a == "attach")
}

/// The path to re-execute on: `real` (the file, links resolved) when it
/// is an app's `Contents/MacOS/<binary>` and this process was started by
/// another path (`started`). `None` when started by the app's own path,
/// or when the file is in no app (the bare layout, `PLY_NO_APP=1`; a
/// `target/release` build).
pub fn bundle_path(started: &Path, real: &Path) -> Option<PathBuf> {
    if started == real {
        return None;
    }
    let macos = real.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let in_app = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension().is_some_and(|e| e == "app");
    in_app.then(|| real.to_path_buf())
}

/// First thing in `main`, while there is one thread: take `ENV_REEXEC`
/// out of the environment and, on macOS, re-execute a window launch
/// started through a link onto the app's own path. Returns only when
/// there is nothing to do or the exec failed; a failure is said on
/// stderr and the window opens as before, without its icon.
pub fn reexec_through_bundle() {
    let again = std::env::var_os(ENV_REEXEC).is_some();
    if again {
        // SAFETY: called first thing in `main`, before any thread exists.
        unsafe { std::env::remove_var(ENV_REEXEC) };
        return;
    }
    // Elsewhere a window's identity is its window class and icon, not
    // the path it was started by.
    if !cfg!(target_os = "macos") {
        return;
    }
    use std::os::unix::process::CommandExt;
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if !is_window_launch(&args) {
        return;
    }
    // The path as exec'd (`_NSGetExecutablePath`, links unresolved): the
    // one AppKit takes the main bundle from.
    let Ok(started) = std::env::current_exe() else {
        return;
    };
    let Ok(real) = std::fs::canonicalize(&started) else {
        return;
    };
    let Some(path) = bundle_path(&started, &real) else {
        return;
    };
    let err = std::process::Command::new(&path)
        .args(&args)
        .env(ENV_REEXEC, "1")
        .exec();
    eprintln!(
        "ply: could not start again as {} ({err}); the window opens without Plyterm's icon",
        path.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_window_launches_are_re_executed() {
        let yes: &[&[&str]] = &[
            &[],
            &["-f"],
            &["--foreground"],
            &["attach"],
            &["attach", "work"],
            &["-f", "attach", "claude-dev"],
        ];
        for args in yes {
            assert!(is_window_launch(args), "{args:?} opens a window");
        }
        let no: &[&[&str]] = &[
            &["ls"],
            &["ls", "--json"],
            &["run", "--tab", "--", "make"],
            &["focus-pane", "3"],
            &["close-pane"],
            &["inspect"],
            &["--version"],
            &["-V"],
            &["--help"],
            &["-f", "ls"],
            &["daemon", "status"],
            &["store", "unlock"],
            &["window", "heal"],
            &["__keep"],
            &["send", "work", "hi"],
            &["hint", "cmd+g"],
            &["keys"],
            &["keys", "--json"],
            &["keys", "--tsv", "tab"],
            &["-f", "keys"],
        ];
        for args in no {
            assert!(!is_window_launch(args), "{args:?} is a command");
        }
    }

    #[test]
    fn a_link_into_an_app_is_replaced_by_the_apps_path() {
        let app = Path::new("/Applications/Plyterm.app/Contents/MacOS/ply");
        assert_eq!(
            bundle_path(Path::new("/Users/u/.local/bin/ply"), app),
            Some(app.to_path_buf())
        );
        // Started relative (`./ply` in Contents/MacOS): exec'd by the
        // full path, harmlessly.
        assert_eq!(
            bundle_path(Path::new("./ply"), app),
            Some(app.to_path_buf())
        );
        // Already the app's own path: nothing to do, which is also what
        // ends the re-executed process's check.
        assert_eq!(bundle_path(app, app), None);
    }

    #[test]
    fn a_file_in_no_app_stays() {
        for real in [
            "/Users/u/.local/bin/ply",
            "/Users/u/src/ply/target/release/ply",
            "/Users/u/Plyterm.app/ply",
            "/Users/u/Plyterm.app/Contents/ply",
            "/Users/u/Plyterm/Contents/MacOS/ply",
            "/Users/u/Plyterm.app/Contents/Resources/ply",
            "/ply",
        ] {
            assert_eq!(
                bundle_path(Path::new("/elsewhere/ply"), Path::new(real)),
                None,
                "{real}"
            );
        }
    }

    /// On the real file system: a link into a scratch app resolves to the
    /// app's path, and the app's path to itself.
    #[test]
    fn links_are_resolved_on_disk() {
        let dir = std::env::temp_dir().join(format!("ply-bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let macos = dir.join("Plyterm.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let exe = macos.join("ply");
        std::fs::write(&exe, b"").unwrap();
        let link = dir.join("bin/ply");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        let real = std::fs::canonicalize(&link).unwrap();
        let app_path = std::fs::canonicalize(&exe).unwrap();
        assert_eq!(bundle_path(&link, &real), Some(app_path.clone()));
        assert_eq!(bundle_path(&app_path, &app_path), None);
        // A bare binary where the link was (`PLY_NO_APP=1`).
        let bare = dir.join("bin/bare");
        std::fs::write(&bare, b"").unwrap();
        let real = std::fs::canonicalize(&bare).unwrap();
        assert_eq!(bundle_path(&bare, &real), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
