//! Who is running a bare `ply`? A bare `ply` from a script or an agent's
//! shell, run to see what it does, used to open a whole window on the
//! user's last session, one more each time. Only a person, the Dock or a
//! window manager's key wants a window from it.

/// Set by Tatami (after 1.7.2) for a program it starts on a key press
/// or to bring back a lost session: the pid it started. A program's
/// children inherit it with a pid that is no longer theirs, so a shell
/// in a terminal Tatami opened carries it for nothing.
pub const TATAMI_LAUNCH_PID: &str = "TATAMI_LAUNCH_PID";

/// Did a window manager start this process for the person, and take the
/// mark out of the environment, so nothing this window starts (plyd, and
/// through it every pane's shell; a `restart now`) carries it. First
/// thing in `main`, while there is one thread.
pub fn take_launch_mark() -> bool {
    let mark = std::env::var(TATAMI_LAUNCH_PID).ok();
    if mark.is_some() {
        // SAFETY: called first thing in `main`, before any thread exists.
        unsafe { std::env::remove_var(TATAMI_LAUNCH_PID) };
    }
    started_for_a_person(
        mark.as_deref(),
        std::process::id(),
        std::os::unix::process::parent_id(),
    )
}

/// The mark names this process (the program the window manager ran
/// ended in `exec ply`, as `ply-main` does) or its parent (it ran `ply`
/// without `exec`). Anything further down the tree was started by
/// something else, a shell, from that program.
fn started_for_a_person(mark: Option<&str>, pid: u32, ppid: u32) -> bool {
    mark.and_then(|m| m.trim().parse::<u32>().ok())
        .is_some_and(|m| m > 1 && (m == pid || m == ppid))
}

/// Is a bare `ply` being run by a script rather than a person, the Dock
/// or a window manager? A person has a terminal on stdin; Plyterm.app's
/// shim runs under launchd with stdin and stdout on /dev/null; a window
/// manager's key marks what it starts (`started_by_wm`, from
/// `take_launch_mark`), since Tatami's children write to its log file.
/// A script or an agent reads what ply prints, so its stdout is a pipe,
/// a file or a socket. `PLY_FOREGROUND` keeps the old behaviour for
/// anyone who launches a window that way on purpose.
pub fn bare_ply_is_from_a_script(started_by_wm: bool) -> bool {
    use std::io::IsTerminal;
    use std::os::fd::AsFd;
    let output_read_back = std::io::stdout()
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| std::fs::File::from(fd).metadata())
        .is_ok_and(|m| output_is_read_back(m.file_type()));
    from_a_script(Launch {
        stdin_terminal: std::io::stdin().is_terminal(),
        foreground: std::env::var_os("PLY_FOREGROUND").is_some(),
        started_by_wm,
        output_read_back,
    })
}

/// What a bare `ply` knows about how it was run.
struct Launch {
    stdin_terminal: bool,
    foreground: bool,
    started_by_wm: bool,
    output_read_back: bool,
}

fn from_a_script(l: Launch) -> bool {
    !(l.stdin_terminal || l.foreground || l.started_by_wm) && l.output_read_back
}

/// Output that someone reads back: a pipe, a file or a socket, not a
/// terminal or /dev/null.
fn output_is_read_back(t: std::fs::FileType) -> bool {
    use std::os::unix::fs::FileTypeExt;
    t.is_fifo() || t.is_file() || t.is_socket()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_counts_for_the_process_tatami_started_and_its_child_only() {
        // ply-main ends in `exec ply`: ply is the pid Tatami started.
        assert!(started_for_a_person(Some("4242"), 4242, 1));
        // A script that runs `ply` without exec.
        assert!(started_for_a_person(Some("4242"), 5000, 4242));
        // A shell in a terminal Tatami started (st is 4242, the shell
        // 4300) runs ply: the mark is inherited, and not ply's.
        assert!(!started_for_a_person(Some("4242"), 5001, 4300));
        assert!(!started_for_a_person(None, 4242, 4242));
        assert!(!started_for_a_person(Some(""), 4242, 1));
        assert!(!started_for_a_person(Some("yes"), 4242, 1));
        assert!(
            !started_for_a_person(Some("1"), 4242, 1),
            "init is everyone's parent"
        );
        assert!(!started_for_a_person(Some("0"), 0, 0));
    }

    fn launch(stdin_terminal: bool, foreground: bool, started_by_wm: bool, read: bool) -> bool {
        from_a_script(Launch {
            stdin_terminal,
            foreground,
            started_by_wm,
            output_read_back: read,
        })
    }

    #[test]
    fn a_window_managers_key_is_a_person_and_a_script_is_still_a_script() {
        // Tatami's key: stdin /dev/null, stdout its log file, marked.
        assert!(!launch(false, false, true, true));
        // The same output unmarked: a script (or an agent) reading it.
        assert!(launch(false, false, false, true));
        // A terminal, PLY_FOREGROUND, the Dock's /dev/null.
        assert!(!launch(true, false, false, true));
        assert!(!launch(false, true, false, true));
        assert!(!launch(false, false, false, false));
    }

    #[test]
    fn what_is_read_back_is_a_pipe_or_a_file() {
        let dir = std::env::temp_dir();
        let file = std::fs::metadata(&dir).unwrap().file_type();
        assert!(!output_is_read_back(file), "a directory");
        let null = std::fs::metadata("/dev/null").unwrap().file_type();
        assert!(
            !output_is_read_back(null),
            "/dev/null: the redirect that passed"
        );
        let me = std::env::current_exe().unwrap();
        assert!(output_is_read_back(
            std::fs::metadata(me).unwrap().file_type()
        ));
    }
}
