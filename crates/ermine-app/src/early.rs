//! Settings that must be known before Chromium starts: they become command-line switches
//! in `on_before_command_line_processing`, so the config files are read here, before
//! `cef::initialize` (the shell's `Core` does not exist yet).

use ermine_core::config::{Config, Scope};
use std::sync::OnceLock;

pub struct Early {
    pub server_allowlist: Vec<String>,
    pub delegate_allowlist: Vec<String>,
    pub proxy: String,
    /// `colors.webpage.preferred_color_scheme`: auto | light | dark.
    pub color_scheme: String,
    /// `colors.webpage.darkmode.enabled`: Chromium's forced dark rendering of pages.
    pub darkmode: bool,
    /// The desktop is in dark mode (consulted for `auto`).
    pub system_dark: bool,
    /// `content.cookies.store` and a non-empty `auth.cookies.persist_session`: session
    /// cookies are written to disk at all (and pruned to the patterns by `cookies.rs`).
    pub store_cookies: bool,
    /// `qt.chromium.process_model`: process-per-site-instance | process-per-site |
    /// single-process (refused, see `warnings`).
    pub process_model: String,
    /// `qt.chromium.low_end_device_mode`: auto | always | never.
    pub low_end: String,
    /// `scrolling.smooth`: Chromium's animated keyboard and wheel scrolling.
    pub smooth_scrolling: bool,
}

static EARLY: OnceLock<Early> = OnceLock::new();

/// Chromium features Ermine turns off on macOS (`--disable-features`). Creating the
/// profile, inside `cef::initialize`, computes the default of Chrome's "create passkeys in
/// iCloud Keychain" preference by asking the passkey agent over a synchronous XPC
/// (`isDeviceConfiguredForPasskeys`, macOS 26.2 on) on the main thread: 2.1 to 2.9 s of a
/// 3.6 s start, cold or warm (`tools/perf.py`; the stack symbolized with CEF's release
/// symbols). With the feature off Chromium asks iCloud Drive's identity token instead,
/// which answers at once; Ermine has no passkey UI the preference would steer.
pub const MAC_DISABLED_FEATURES: &str = "WebAuthnICloudKeychainUseDeviceConfiguredForPasskeys";

pub fn load() -> &'static Early {
    EARLY.get_or_init(|| {
        let dir = crate::ermine_dir();
        let mut config = Config::new();
        for (name, scope) in [
            ("config.toml", Scope::File),
            ("autoconfig.toml", Scope::Auto),
        ] {
            if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
                let _ = config.load_toml(&text, scope);
            }
        }
        Early {
            server_allowlist: config.get_str_list("auth.kerberos.server_allowlist"),
            delegate_allowlist: config.get_str_list("auth.kerberos.delegate_allowlist"),
            proxy: config.get_string("content.proxy"),
            color_scheme: config.get_string("colors.webpage.preferred_color_scheme"),
            darkmode: config.get_bool("colors.webpage.darkmode.enabled"),
            system_dark: system_dark(),
            store_cookies: config.get_bool("content.cookies.store")
                && !config
                    .get_str_list("auth.cookies.persist_session")
                    .is_empty(),
            process_model: config.get_string("qt.chromium.process_model"),
            low_end: config.get_string("qt.chromium.low_end_device_mode"),
            smooth_scrolling: config.get_bool("scrolling.smooth"),
        }
    })
}

/// Whether the desktop prefers dark colours (macOS appearance, GNOME colour scheme, or a
/// dark GTK theme name).
pub fn system_dark() -> bool {
    if cfg!(target_os = "macos") {
        return std::process::Command::new("defaults")
            .args(["read", "-g", "AppleInterfaceStyle"])
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .eq_ignore_ascii_case("dark")
            });
    }
    if let Ok(o) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
        && o.status.success()
    {
        return String::from_utf8_lossy(&o.stdout).contains("dark");
    }
    std::env::var("GTK_THEME").is_ok_and(|t| t.to_ascii_lowercase().contains("dark"))
}

/// Chromium switches derived from the early config: `(name, value)`; a `None` value is a
/// bare switch.
pub fn switches(early: &Early) -> Vec<(&'static str, Option<String>)> {
    let mut out = Vec::new();
    let allowlist = match std::env::var("ERMINE_AUTH_SERVER_ALLOWLIST") {
        Ok(env) => env,
        Err(_) => early.server_allowlist.join(","),
    };
    if !allowlist.is_empty() {
        out.push(("auth-server-allowlist", Some(allowlist)));
    }
    if !early.delegate_allowlist.is_empty() {
        out.push((
            "auth-negotiate-delegate-allowlist",
            Some(early.delegate_allowlist.join(",")),
        ));
    }
    match early.proxy.trim() {
        "" | "system" => {}
        "none" => out.push(("no-proxy-server", None)),
        p if p.starts_with("pac+") => out.push(("proxy-pac-url", Some(p[4..].to_string()))),
        p if p.ends_with(".pac") => out.push(("proxy-pac-url", Some(p.to_string()))),
        p => out.push(("proxy-server", Some(p.to_string()))),
    }
    let dark = match early.color_scheme.as_str() {
        "dark" => true,
        "light" => false,
        _ => early.system_dark,
    };
    if dark {
        // Chromium's UI theme, which is what `prefers-color-scheme` reports to pages.
        out.push(("force-dark-mode", None));
    }
    if early.darkmode {
        out.push(("enable-features", Some("WebContentsForceDark".into())));
    }
    // One renderer per site instead of one per tab (site isolation stays: a process still
    // hosts one site). `single-process` is refused (`warnings`): CEF does not support it
    // and it puts every site in the browser process.
    if early.process_model == "process-per-site" {
        out.push(("process-per-site", None));
    }
    match early.low_end.as_str() {
        "always" => out.push(("enable-low-end-device-mode", None)),
        "never" => out.push(("disable-low-end-device-mode", None)),
        _ => {} // auto: Chromium decides by the machine's memory
    }
    // qutebrowser's default: keyboard and wheel scrolling jump, as Ermine's own scroll
    // commands do, instead of animating over several frames.
    if !early.smooth_scrolling {
        out.push(("disable-smooth-scrolling", None));
    }
    out
}

/// Early settings Ermine refuses, as statusbar warnings once the first tab is open.
pub fn warnings(early: &Early) -> Vec<String> {
    let mut out = Vec::new();
    if early.process_model == "single-process" {
        out.push(
            "qt.chromium.process_model: single-process is not supported (CEF does not \
             support it, and it runs every site inside the browser process); using \
             process-per-site-instance"
                .to_string(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn early(proxy: &str, scheme: &str, system_dark: bool) -> Early {
        Early {
            server_allowlist: vec![],
            delegate_allowlist: vec![],
            proxy: proxy.into(),
            color_scheme: scheme.into(),
            darkmode: false,
            system_dark,
            store_cookies: true,
            process_model: "process-per-site-instance".into(),
            low_end: "auto".into(),
            smooth_scrolling: true,
        }
    }

    #[test]
    fn switch_list() {
        let mut e = early("pac+http://proxy/wpad.dat", "light", true);
        e.server_allowlist = vec!["*.corp.example.com".into(), "intranet".into()];
        e.delegate_allowlist = vec!["kdc".into()];
        let s = switches(&e);
        assert!(s.contains(&(
            "auth-server-allowlist",
            Some("*.corp.example.com,intranet".into())
        )));
        assert!(s.contains(&("auth-negotiate-delegate-allowlist", Some("kdc".into()))));
        assert!(s.contains(&("proxy-pac-url", Some("http://proxy/wpad.dat".into()))));
        assert!(!s.iter().any(|(n, _)| *n == "force-dark-mode"));
        assert_eq!(
            switches(&early("none", "light", false)),
            vec![("no-proxy-server", None)]
        );
        assert_eq!(
            switches(&early("socks5://localhost:1080", "light", false)),
            vec![("proxy-server", Some("socks5://localhost:1080".into()))]
        );
        assert!(switches(&early("system", "light", false)).is_empty());
        assert_eq!(
            switches(&early("system", "auto", true)),
            vec![("force-dark-mode", None)]
        );
        assert_eq!(
            switches(&early("system", "dark", false)),
            vec![("force-dark-mode", None)]
        );
        let mut e = early("system", "auto", false);
        e.darkmode = true;
        assert_eq!(
            switches(&e),
            vec![("enable-features", Some("WebContentsForceDark".into()))]
        );
    }

    #[test]
    fn memory_and_scrolling_switches() {
        let with = |model: &str, low_end: &str, smooth: bool| {
            let mut e = early("system", "light", false);
            e.process_model = model.into();
            e.low_end = low_end.into();
            e.smooth_scrolling = smooth;
            (switches(&e), warnings(&e))
        };
        // qutebrowser's defaults, except scrolling.smooth: nothing to pass.
        assert_eq!(
            with("process-per-site-instance", "auto", true),
            (vec![], vec![])
        );
        assert_eq!(
            with("process-per-site", "always", false).0,
            vec![
                ("process-per-site", None),
                ("enable-low-end-device-mode", None),
                ("disable-smooth-scrolling", None)
            ]
        );
        assert_eq!(
            with("process-per-site-instance", "never", true).0,
            vec![("disable-low-end-device-mode", None)]
        );
        // single-process is refused with a warning, not passed on.
        let (s, w) = with("single-process", "auto", true);
        assert!(s.is_empty(), "{s:?}");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("single-process is not supported"), "{w:?}");
    }
}
