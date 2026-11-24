//! The product's name in every form it takes: app and command name,
//! bundle id, LaunchAgent label, keychain service, data directory,
//! environment variables, window titles, file names and the log prefix.
//! Renaming the app is an edit to this file (plus the variables at the
//! top of each script in `scripts/`).
//!
//! `legacy` holds the names the app had before 3.0.0, which only the
//! one-time migration (`migrate`) and the lazy keychain move (`secrets`)
//! read.

// The literal macros exist so `concat!` can build constants from the name
// (`concat!` takes literals, not consts). Everything else uses the consts.
macro_rules! cli_name {
    () => {
        "pluck"
    };
}

/// Shown in window titles, messages and the bundle (`Pluck.app`).
pub const APP_NAME: &str = "Pluck";
/// What Pluck is, in one line (Settings › About, Cargo.toml's
/// `description`, the README's first line say the same).
pub const TAGLINE: &str = "One key to reach everything: clipboard history, notes and secrets, \
     Kludge, Issei, Ply, Tatami, containers and Artifactory.";
/// The executable and command (`pluck copy`, `pluck daemon`).
pub const CLI: &str = cli_name!();
/// `CFBundleIdentifier` of `Pluck.app` (`scripts/bundle-app.sh` writes the
/// same one); LaunchServices passes it in `__CFBundleIdentifier`.
pub const BUNDLE_ID: &str = "com.dhishumb.pluck";
/// The LaunchAgent's label and plist name
/// (`~/Library/LaunchAgents/com.dhishumb.pluck.plist`).
pub const AGENT_LABEL: &str = "com.dhishumb.pluck";
/// Keychain service the secret values are stored under.
pub const KEYCHAIN_SERVICE: &str = "Pluck";
/// Keychain service of the data files' key (3.17.0; account `db-key`,
/// see `paths::key_account`).
pub const DATA_KEY_SERVICE: &str = "dev.dhishumb.pluck";
/// The data directory's name under `$HOME`.
pub const DATA_DIR: &str = ".pluck";
/// Overrides `~/.pluck` (tests, scratch daemons).
pub const HOME_ENV: &str = "PLUCK_HOME";
/// A daemon that must not touch the system clipboard or register hotkeys.
pub const ISOLATED_ENV: &str = "PLUCK_ISOLATED";
/// The panel window's title; tiler rules match it (decision 16).
pub const PANEL_TITLE: &str = "Pluck panel";
/// The Settings window's title.
pub const SETTINGS_TITLE: &str = "Pluck Settings";
/// Every log line the app writes starts with `pluck: `.
pub const LOG_PREFIX: &str = cli_name!();
/// winit / Wayland app id of the panel and of the Settings window.
pub const APP_ID: &str = cli_name!();
pub const SETTINGS_APP_ID: &str = concat!(cli_name!(), "-settings");

/// Files in the data directory.
pub const SOCKET_FILE: &str = concat!(cli_name!(), ".sock");
pub const LOCK_FILE: &str = concat!(cli_name!(), ".lock");
pub const LOG_FILE: &str = concat!(cli_name!(), ".log");
/// The supervisor's own stderr for the job (only what is printed before
/// `log::install` takes over): launchd's on macOS, systemd's on Linux
/// (3.38.0, the unit's `StandardError=append:`).
#[cfg_attr(not(unix), allow(dead_code))]
#[cfg(not(target_os = "linux"))]
pub const LAUNCHD_LOG_FILE: &str = "launchd.log";
#[cfg(target_os = "linux")]
pub const LAUNCHD_LOG_FILE: &str = "systemd.log";

/// The app's names before 3.0.0, read only by `migrate` and by the lazy
/// keychain move in `store::fetch_secret`.
pub mod legacy {
    pub const APP_NAME: &str = "Hoarder";
    pub const AGENT_LABEL: &str = "Hoarder";
    pub const KEYCHAIN_SERVICE: &str = "Hoarder";
    pub const DATA_DIR: &str = ".hoarder";
    #[allow(dead_code)] // documented here; the installer tears the bundle down
    pub const BUNDLE_ID: &str = "com.dhishumb.hoarder";
}

/// `eprintln!` with the `pluck: ` prefix: the one logging call. The daemon's
/// stderr goes to `pluck.log` (`log::install`), a client's to the terminal.
/// In tests each line is also kept (`said`), so a test can check that a
/// secret never reaches the log (3.36.0).
macro_rules! say {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        #[cfg(test)]
        $crate::brand::keep_said(&line);
        eprintln!("{}: {}", $crate::brand::LOG_PREFIX, line);
    }};
}

/// Every line `say!` wrote in this test process.
#[cfg(test)]
static SAID: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(test)]
pub fn keep_said(line: &str) {
    let mut s = SAID.lock().unwrap_or_else(|p| p.into_inner());
    s.push_str(line);
    s.push('\n');
}

/// What `say!` wrote so far in this test process (every test's lines).
#[cfg(test)]
pub fn said() -> String {
    SAID.lock().unwrap_or_else(|p| p.into_inner()).clone()
}
