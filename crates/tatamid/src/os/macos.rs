//! macOS: AppKit's run loop, the Accessibility platform, launchd.

use std::path::PathBuf;

pub use tatami_platform::MacPlatform as Backend;
pub use tatami_platform::runloop::MainLoop;

// Gives the bare binary a bundle identity so the Accessibility permission
// is granted to "tatami" and survives rebuilds of a signed binary.
embed_plist::embed_info_plist!("../../Info.plist");

/// What `edit-config` opens the file with when `general.editor` is empty:
/// TextEdit, which every Mac has.
pub const DEFAULT_EDITOR: &str = "open -t";

pub fn main_loop() -> MainLoop {
    let mtm = objc2::MainThreadMarker::new().expect("tatamid must start on the main thread");
    MainLoop::new(mtm)
}

pub fn platform(_main_loop: &MainLoop) -> Backend {
    Backend::new()
}

/// Without Accessibility nothing works; ask once, loudly, and let the
/// platform's trust poll tell the reactor when the user grants it.
pub fn trusted() -> bool {
    let trusted = tatami_platform::ax::is_trusted();
    if !trusted {
        tracing::warn!(
            "Accessibility not granted: System Settings → Privacy & Security → Accessibility → enable tatamid (or the terminal it runs from)"
        );
        tatami_platform::ax::prompt_trust();
    }
    trusted
}

/// The launchd agent `tatami service install|enable` writes; its presence
/// is what "start at login" means.
pub fn start_at_login() -> bool {
    std::env::var_os("HOME").is_some_and(|h| {
        PathBuf::from(h)
            .join("Library/LaunchAgents/com.vgupta.tatami.plist")
            .exists()
    })
}

/// Quitting the daemon leaves every app running, so a quit and a crash
/// restore alike; only X11, where the daemon is the session, tells them
/// apart.
pub fn note_clean_quit() {}

pub fn quit_was_clean() -> bool {
    false
}
