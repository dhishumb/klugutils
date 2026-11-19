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
    match Backend::new(main_loop) {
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

/// The session file starts the daemon; there is no agent to look for.
pub fn start_at_login() -> bool {
    false
}
