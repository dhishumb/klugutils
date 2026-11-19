//! Linux: a poll loop over the X connection, the X11 platform, and a
//! session that starts the daemon itself (`~/.xinitrc`).

pub use tatami_x11::X11Platform as Backend;
pub use tatami_x11::mainloop::MainLoop;

/// What `edit-config` opens the file with when `general.editor` is empty.
pub const DEFAULT_EDITOR: &str = "xdg-open";

pub fn main_loop() -> MainLoop {
    match MainLoop::new() {
        Ok(m) => m,
        Err(e) => {
            tracing::error!("main loop: {e}");
            std::process::exit(2);
        }
    }
}

/// Connect and become the window manager. Another one already running is
/// a quiet, clean exit, like a taken socket: whatever started us must not
/// start us again.
pub fn platform(main_loop: &MainLoop) -> Backend {
    let commands = tatami_state::state_dir().join("x11-commands");
    match Backend::new(main_loop, commands) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("{e}; this one exits");
            std::process::exit(0);
        }
    }
}

/// X has no permission to wait for: the window manager is whoever holds
/// the root window, and `platform` settled that.
pub fn trusted() -> bool {
    true
}

fn clean_quit_mark() -> std::path::PathBuf {
    tatami_state::state_dir().join("clean-quit")
}

/// The daemon is the session here: when it quits, every window goes
/// with it. Leave word that this was asked for, so the next start does
/// not take the saved layout for a session that crashed and relaunch it.
pub fn note_clean_quit() {
    if let Err(e) = std::fs::write(clean_quit_mark(), "") {
        tracing::warn!("clean-quit mark: {e}");
    }
}

/// Whether the last daemon quit on request (asked once: the mark is
/// taken). Without it the X server, or the daemon, died: restore.
pub fn quit_was_clean() -> bool {
    std::fs::remove_file(clean_quit_mark()).is_ok()
}

/// The session file starts the daemon; there is no agent to look for.
pub fn start_at_login() -> bool {
    false
}
