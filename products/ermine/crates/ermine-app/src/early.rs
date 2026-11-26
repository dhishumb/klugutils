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
    /// Page behaviour that only a switch sets (`content_switches`).
    pub content: Vec<(&'static str, Option<String>)>,
    /// `content.headers.accept_language` as CEF's `accept_language_list` (empty: CEF's
    /// default from the system locale). CEF rewrites Chromium's preference from it, so
    /// it cannot change at runtime.
    pub accept_languages: String,
    /// `qt.chromium.process_model`: process-per-site-instance | process-per-site |
    /// single-process (refused, see `warnings`).
    pub process_model: String,
    /// `qt.chromium.low_end_device_mode`: auto | always | never.
    pub low_end: String,
    /// `chromium.components.enabled`: Chromium's component updater may call Google.
    pub components: bool,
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

/// Chromium features Ermine turns off everywhere (`--disable-features`): each runs a process
/// or threads Ermine has no use for (docs/PERFORMANCE.md, "Processes and threads").
/// - `EnableHangWatcher`, `EnableHangWatcherOnGpuProcess`: a thread in every process that
///   reports hangs to crash reporting and metrics, which CEF does not have. The GPU
///   watchdog, which recovers from a hung GPU, is separate and stays.
/// - `WebUsbDeviceDetection`: a libusb hot-plug listener (two browser threads) that offers
///   a WebUSB device's landing page; WebUSB is off (`hardening::DISABLED_BLINK_FEATURES`).
///
/// Kept on purpose: the spare renderer (`SpareRendererForSitePerProcess`; one idle
/// process, 13 threads, 25 MiB). Without it every new tab and cross-site navigation waits
/// for a renderer to start: a new tab took 125 to 240 ms instead of 20 to 37 ms.
pub const DISABLED_FEATURES: &str =
    "EnableHangWatcher,EnableHangWatcherOnGpuProcess,WebUsbDeviceDetection";

/// Bare switches Ermine always passes. `disable-stack-profiler`: Chromium samples the main
/// threads' stacks for its metrics (a thread in four processes, and the sampling), which
/// CEF never reports.
pub const LEAN_SWITCHES: &[&str] = &["disable-stack-profiler"];

/// Switches that keep Chromium's own background services from calling Google (or any
/// host) unasked; docs/SECURITY.md ("What leaves your computer") lists what each stopped,
/// measured with a net log behind a refusing proxy. Ermine's own downloads (the safety
/// lists, the update check, block lists) are CEF `URLRequest`s and not affected.
/// - `disable-background-networking`: the umbrella switch (variations seed, component
///   and extension updates, Safe Browsing list updates, translate ranking, the network
///   time and other startup fetches of the Chrome layer);
/// - `disable-domain-reliability`: the network error reports to Google's collectors;
/// - `disable-client-side-phishing-detection`: Chromium's phishing classifier and its
///   model download (Ermine checks pages itself, `content.safety`);
/// - `disable-breakpad`: no crash dump collection (CEF ships no crash reporter config,
///   so none was uploaded; this keeps it so);
/// - `disable-sync`, `no-first-run`, `no-default-browser-check`, `disable-default-apps`:
///   Chrome-layer services with no use in Ermine.
pub const QUIET_SWITCHES: &[&str] = &[
    "disable-background-networking",
    "disable-domain-reliability",
    "disable-client-side-phishing-detection",
    "disable-breakpad",
    "disable-sync",
    "no-first-run",
    "no-default-browser-check",
    "disable-default-apps",
];

/// Chromium features Ermine turns off because they call out (`--disable-features`; each
/// name is one of this CEF's, checked against the framework's strings):
/// - `NetworkTimeServiceQuerying`: the clock check against `clients2.google.com/time`
///   (1.18.2 asked it at every start);
/// - `AimEnabled`, `AimServerEligibilityEnabled`, `AimServerRequestOnStartupEnabled`:
///   Chrome's "AI Mode", whose eligibility check fetched `www.google.com/async/folae` at
///   every start (Ermine has no omnibox to show it in);
/// - `PreconnectToSearch`: a connection to the default search engine at start;
/// - `OptimizationHints`, `OptimizationTargetPrediction`: the optimization guide's hints
///   per visited page and its model downloads;
/// - `Translate`: page language detection and the translate service;
/// - `MediaRouter`, `DialMediaRouteProvider`, `CastMediaRouteProvider`: casting, which
///   looks for devices on the local network (mDNS, DIAL);
/// - `AutofillServerCommunication`: form field type queries to Google's autofill server.
pub const QUIET_FEATURES: &str = "NetworkTimeServiceQuerying,AimEnabled,\
AimServerEligibilityEnabled,AimServerRequestOnStartupEnabled,PreconnectToSearch,\
OptimizationHints,OptimizationTargetPrediction,Translate,MediaRouter,DialMediaRouteProvider,\
CastMediaRouteProvider,AutofillServerCommunication";

/// Linux (3.6.0): where Chromium keeps the cookie key (OSCrypt), as `--password-store`.
/// Chromium picks the store by desktop: GNOME-like desktops get the Secret Service, any
/// other (dwm, i3, openbox, a bare X session) the fixed key `peanuts` (`v10`), which
/// protects nothing. Ermine asks for the Secret Service by name (`gnome-libsecret`: any
/// Secret Service: GNOME Keyring, KeePassXC), where its own store key and saved logins
/// already are. Without one running Chromium falls back to the fixed key as before, and
/// cookies written under that key still decrypt after the switch. Test
/// instances (`main::test_mock_keychain`) take `basic`, the counterpart of macOS's mock
/// Keychain: a test never adds an item to the Secret Service of the session it runs in.
/// A `--password-store` on Ermine's own command line wins (`main.rs` checks for one).
/// `None` on macOS, whose key is in the Keychain item `keychain_account_name` names.
///
/// `in_memory` (the login keyring is locked or missing at start,
/// `secret_service::State::keep_chromium_away`): the run has a throwaway profile in the
/// runtime directory (`main::throwaway_profile`), removed at quit, and
/// `basic` keeps Chromium from asking the Secret Service, which would raise its unlock
/// dialog. `basic` on the real profile instead would cost every cookie saved under the
/// keyring's key: Chromium drops the ones it cannot decrypt (measured on CEF 156: a cookie
/// set under `gnome-libsecret` was gone after one `basic` run).
pub fn password_store(linux: bool, test: bool, in_memory: bool) -> Option<&'static str> {
    match (linux, test, in_memory) {
        (false, _, _) => None,
        (true, true, _) | (true, false, true) => Some("basic"),
        (true, false, false) => Some("gnome-libsecret"),
    }
}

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
            content: content_switches(&config),
            accept_languages: crate::site_settings::accept_languages(
                &config.get_string("content.headers.accept_language"),
            ),
            process_model: config.get_string("qt.chromium.process_model"),
            low_end: config.get_string("qt.chromium.low_end_device_mode"),
            components: config.get_bool("chromium.components.enabled"),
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
    out.extend(early.content.iter().cloned());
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
    if !early.components {
        // `chromium.components.enabled` off: no component is registered, and the one or
        // two Chromium asks for on demand (an "AI Mode" eligibility list in 156) go to a
        // local port nothing listens on instead of `update.googleapis.com`.
        out.push(("disable-component-update", None));
        out.push((
            "component-updater",
            Some("url-source=http://127.0.0.1:9/".into()),
        ));
    }
    out
}

/// Settings Chromium only takes as a switch, so they need a restart (qutebrowser's
/// `qtargs.py` mapping): `content.autoplay`, `scrolling.smooth`,
/// `content.prefers_reduced_motion`, `content.webrtc_ip_handling_policy`,
/// `content.cache.size` and `content.hyperlink_auditing`. Global values only.
pub fn content_switches(config: &Config) -> Vec<(&'static str, Option<String>)> {
    let mut out = Vec::new();
    if !config.get_bool("content.autoplay") {
        out.push(("autoplay-policy", Some("user-gesture-required".into())));
    }
    out.push(if config.get_bool("scrolling.smooth") {
        ("enable-smooth-scrolling", None)
    } else {
        ("disable-smooth-scrolling", None)
    });
    if config.get_bool("content.prefers_reduced_motion") {
        out.push(("force-prefers-reduced-motion", None));
    }
    let policy = match config
        .get_string("content.webrtc_ip_handling_policy")
        .as_str()
    {
        "default-public-and-private-interfaces" => Some("default_public_and_private_interfaces"),
        "default-public-interface-only" => Some("default_public_interface_only"),
        "disable-non-proxied-udp" => Some("disable_non_proxied_udp"),
        _ => None, // all-interfaces: Chromium's default
    };
    if let Some(p) = policy {
        out.push(("force-webrtc-ip-handling-policy", Some(p.into())));
    }
    if let Some(bytes) = config.get("content.cache.size").as_int() {
        out.push(("disk-cache-size", Some(bytes.max(0).to_string())));
    }
    if !config.get_bool("content.hyperlink_auditing") {
        out.push(("no-pings", None));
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
            content: vec![],
            accept_languages: String::new(),
            process_model: "process-per-site-instance".into(),
            low_end: "auto".into(),
            components: true,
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
    fn component_updater_off_by_default() {
        let mut e = early("system", "light", false);
        e.components = false;
        let s = switches(&e);
        assert!(s.contains(&("disable-component-update", None)), "{s:?}");
        assert!(
            s.iter().any(|(n, v)| *n == "component-updater"
                && v.as_deref().is_some_and(|v| v.contains("127.0.0.1"))),
            "{s:?}"
        );
        let defaults = Config::new();
        assert!(!defaults.get_bool("chromium.components.enabled"));
    }

    #[test]
    fn cookie_key_store() {
        // Linux: the Secret Service, whatever the desktop; tests: the fixed key, never
        // an item in the session's Secret Service; macOS: the Keychain, no switch.
        assert_eq!(password_store(true, false, false), Some("gnome-libsecret"));
        assert_eq!(password_store(true, true, false), Some("basic"));
        assert_eq!(password_store(false, false, false), None);
        assert_eq!(password_store(false, true, false), None);
        // A locked keyring at start: a throwaway profile, and Chromium never asks.
        assert_eq!(password_store(true, false, true), Some("basic"));
        assert_eq!(password_store(false, false, true), None);
    }

    #[test]
    fn content_switch_list() {
        let config = |toml: &str| {
            let mut c = Config::new();
            c.load_toml(toml, Scope::File).unwrap();
            c
        };
        // The defaults: smooth scrolling on (Ermine's, since 3.1.0), hyperlink auditing off.
        assert_eq!(
            content_switches(&config("")),
            vec![("enable-smooth-scrolling", None), ("no-pings", None)]
        );
        assert_eq!(
            content_switches(&config("\"scrolling.smooth\" = false"))[0],
            ("disable-smooth-scrolling", None)
        );
        let all = config(
            r#"
"content.autoplay" = false
"scrolling.smooth" = true
"content.prefers_reduced_motion" = true
"content.webrtc_ip_handling_policy" = "default-public-interface-only"
"content.cache.size" = 52428800
"content.hyperlink_auditing" = true
"#,
        );
        assert_eq!(
            content_switches(&all),
            vec![
                ("autoplay-policy", Some("user-gesture-required".into())),
                ("enable-smooth-scrolling", None),
                ("force-prefers-reduced-motion", None),
                (
                    "force-webrtc-ip-handling-policy",
                    Some("default_public_interface_only".into())
                ),
                ("disk-cache-size", Some("52428800".into())),
            ]
        );
    }

    #[test]
    fn memory_switches() {
        let with = |model: &str, low_end: &str| {
            let mut e = early("system", "light", false);
            e.process_model = model.into();
            e.low_end = low_end.into();
            (switches(&e), warnings(&e))
        };
        // qutebrowser's defaults: nothing to pass.
        assert_eq!(with("process-per-site-instance", "auto"), (vec![], vec![]));
        assert_eq!(
            with("process-per-site", "always").0,
            vec![
                ("process-per-site", None),
                ("enable-low-end-device-mode", None)
            ]
        );
        assert_eq!(
            with("process-per-site-instance", "never").0,
            vec![("disable-low-end-device-mode", None)]
        );
        // single-process is refused with a warning, not passed on.
        let (s, w) = with("single-process", "auto");
        assert!(s.is_empty(), "{s:?}");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("single-process is not supported"), "{w:?}");
    }
}
