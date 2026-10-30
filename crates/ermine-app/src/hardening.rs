//! Chromium's sandbox and site isolation, verified rather than assumed, and the web
//! platform features Ermine turns off.
//!
//! The sandbox depends on how the processes are built and started (macOS: the helper calls
//! `cef_sandbox_initialize` and gets `--seatbelt-client`; Linux: the namespace sandbox,
//! `chrome-sandbox` is not setuid), so `check` looks at the running renderer processes
//! themselves: macOS asks the kernel (`sandbox_check`), Linux reads `/proc/PID/status`
//! (a nested PID namespace and a seccomp-bpf filter). Site isolation has no per-process
//! trace; it is on unless a switch turns it off (Chromium's desktop default, which Alloy
//! style keeps: `chrome://process-internals` says "Site Per Process").
//!
//! `spawn_startup_check` logs one line once the first renderer runs:
//! `sandbox: on (...), site isolation: on (...)`; `ermine://version` shows the same.
//!
//! `content.javascript.jit` is Chromium's per-site `JAVASCRIPT_JIT` content setting: a
//! site whose setting is "block" gets renderers started with `--js-flags=--jitless`
//! (`ChromeContentBrowserClient::IsJitDisabledForSite`, `RenderProcessHostImpl`). Ermine
//! keeps the default in step with the setting's global value (`sync_jit`) and, before each
//! navigation, writes or removes the exception for the URL's site (`jit_navigation`).

use cef::{ContentSettingTypes, ContentSettingValues, ImplRequestContext, RequestContext};
use ermine_core::config::Config;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, RwLock};

/// Blink features with no UI in Ermine: the device choosers (WebUSB, WebHID, Web Serial,
/// Web Bluetooth) have none in Alloy style, so Chromium answers "no device selected" at
/// best, and Web Bluetooth's request blocks the browser's main thread inside IOBluetooth
/// on macOS (verified 1.1.2). Turned off, the APIs are absent (`navigator.usb` is
/// undefined) and sites take their no-support path.
pub const DISABLED_BLINK_FEATURES: &str = "WebBluetooth,WebUSB,WebHID,Serial";

/// The verdict for the log line and `ermine://version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub sandbox: Option<bool>,
    pub sandbox_why: String,
    pub site_isolation: bool,
    pub site_isolation_why: String,
}

impl Status {
    pub fn sandbox_text(&self) -> String {
        let state = match self.sandbox {
            Some(true) => "on",
            Some(false) => "off",
            None => "unverified",
        };
        format!("{state} ({})", self.sandbox_why)
    }

    pub fn site_isolation_text(&self) -> String {
        format!(
            "{} ({})",
            if self.site_isolation { "on" } else { "off" },
            self.site_isolation_why
        )
    }

    pub fn line(&self) -> String {
        format!(
            "sandbox: {}, site isolation: {}",
            self.sandbox_text(),
            self.site_isolation_text()
        )
    }
}

/// The browser's switches that bear on the verdict, read once on the main thread.
#[derive(Debug, Clone, Default)]
pub struct Switches {
    pub no_sandbox: bool,
    /// The switch (and value) that turns site isolation off, if any.
    pub site_isolation_off: Option<String>,
}

static SWITCHES: Mutex<Option<Switches>> = Mutex::new(None);

/// Read the browser process's command line (after `on_before_command_line_processing`).
pub fn read_switches() -> Switches {
    let Some(cmd) = cef::command_line_get_global() else {
        return Switches::default();
    };
    use cef::{CefString, ImplCommandLine};
    let has = |name: &str| cmd.has_switch(Some(&CefString::from(name))) != 0;
    let value =
        |name: &str| CefString::from(&cmd.switch_value(Some(&CefString::from(name)))).to_string();
    let site_isolation_off = site_isolation_off(
        |n| has(n),
        &value("disable-features"),
        &value("enable-features"),
    );
    let s = Switches {
        no_sandbox: has("no-sandbox") || !cfg!(feature = "sandbox"),
        site_isolation_off,
    };
    if let Ok(mut g) = SWITCHES.lock() {
        *g = Some(s.clone());
    }
    s
}

/// The switch that turns site isolation off, from `has(switch)` and the feature lists.
/// `--process-per-site` (`qt.chromium.process_model`) is not one: it shares a process
/// between the tabs of one site, and a cross-site frame still gets a process of its own
/// (`tools/perf.py --only models`: a page with a cross-site iframe runs in two renderers
/// in both models).
pub fn site_isolation_off(
    has: impl Fn(&str) -> bool,
    disable_features: &str,
    enable_features: &str,
) -> Option<String> {
    for switch in [
        "disable-site-isolation-trials",
        "single-process",
        "process-per-tab",
    ] {
        if has(switch) {
            return Some(format!("--{switch}"));
        }
    }
    if disable_features
        .split(',')
        .any(|f| f.trim() == "SitePerProcess")
    {
        return Some("--disable-features=SitePerProcess".into());
    }
    // `SitePerProcessOnlyForHighMemoryClients` keeps it off below a memory threshold.
    if enable_features.split(',').any(|f| {
        f.trim()
            .starts_with("SitePerProcessOnlyForHighMemoryClients")
    }) {
        return Some("--enable-features=SitePerProcessOnlyForHighMemoryClients".into());
    }
    None
}

/// Run the check now (on any thread): the switches plus every renderer below this process.
pub fn check() -> Status {
    let switches = SWITCHES
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default();
    let renderers = renderer_pids();
    let probes: Vec<(u32, Probe)> = renderers.iter().map(|&p| (p, probe(p))).collect();
    verdict(&switches, &probes)
}

/// What the OS says about one renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Sandboxed(&'static str),
    NotSandboxed(String),
    /// Gone or unreadable (it may have exited between listing and probing).
    Unknown,
}

pub fn verdict(switches: &Switches, probes: &[(u32, Probe)]) -> Status {
    let (site_isolation, site_isolation_why) = match &switches.site_isolation_off {
        Some(switch) => (false, switch.clone()),
        None => (true, "site-per-process".to_string()),
    };
    let (sandbox, sandbox_why) = if switches.no_sandbox {
        (
            Some(false),
            if cfg!(feature = "sandbox") {
                "--no-sandbox".to_string()
            } else {
                "built without the sandbox feature".to_string()
            },
        )
    } else if let Some((pid, Probe::NotSandboxed(why))) = probes
        .iter()
        .find(|(_, p)| matches!(p, Probe::NotSandboxed(_)))
    {
        (Some(false), format!("renderer {pid}: {why}"))
    } else {
        let kinds: Vec<&str> = probes
            .iter()
            .filter_map(|(_, p)| match p {
                Probe::Sandboxed(kind) => Some(*kind),
                _ => None,
            })
            .collect();
        match kinds.first() {
            Some(kind) => (
                Some(true),
                format!(
                    "{kind}, {} renderer{} checked",
                    kinds.len(),
                    if kinds.len() == 1 { "" } else { "s" }
                ),
            ),
            None => (None, "no renderer process to check yet".to_string()),
        }
    };
    Status {
        sandbox,
        sandbox_why,
        site_isolation,
        site_isolation_why,
    }
}

/// Log the verdict once a renderer runs (polled for 30 s from a thread of its own).
pub fn spawn_startup_check() {
    let _ = std::thread::Builder::new()
        .name("sandbox-check".into())
        .spawn(|| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let status = check();
                if status.sandbox.is_some() || std::time::Instant::now() >= deadline {
                    if status.sandbox == Some(true) && status.site_isolation {
                        tracing::info!("{}", status.line());
                    } else {
                        tracing::warn!("{}", status.line());
                    }
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
}

const JIT: &str = "content.javascript.jit";

/// The config `jit_navigation` reads: `on_before_browse` can run while the shell is
/// borrowed (a browser created synchronously starts navigating), so it keeps a copy.
static JIT_CONFIG: RwLock<Option<Config>> = RwLock::new(None);
/// The default last written to the global request context: 0 none (CEF not up yet), 1 on,
/// 2 off.
static JIT_DEFAULT: AtomicU8 = AtomicU8::new(0);

/// The config changed (or was loaded): keep a copy and, once CEF runs, the default.
pub fn sync_jit(config: &Config) {
    let on = config.get_bool(JIT);
    if let Ok(mut g) = JIT_CONFIG.write() {
        *g = Some(config.clone());
    }
    if JIT_DEFAULT.load(Ordering::Relaxed) != 0 {
        set_jit_default(on);
    }
}

/// CEF is up: write the default for the first time (private windows' contexts inherit it).
pub fn jit_ready() {
    let on = JIT_CONFIG
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|c| c.get_bool(JIT)))
        .unwrap_or(true);
    set_jit_default(on);
}

fn set_jit_default(on: bool) {
    let want = if on { 1 } else { 2 };
    if JIT_DEFAULT.swap(want, Ordering::Relaxed) == want {
        return;
    }
    if let Some(ctx) = cef::request_context_get_global_context() {
        ctx.set_content_setting(None, None, ContentSettingTypes::JAVASCRIPT_JIT, value(on));
        tracing::info!(
            "javascript jit: {} by default",
            if on { "on" } else { "off" }
        );
    }
}

fn value(on: bool) -> ContentSettingValues {
    if on {
        ContentSettingValues::ALLOW
    } else {
        ContentSettingValues::BLOCK
    }
}

/// Before a navigation of any frame (UI thread, so the write is synchronous and in place
/// when Chromium picks the process): an exception for `url`'s site when its pattern value
/// differs from the global one, none otherwise. Writing every time also replaces what an
/// earlier config left in the profile, and an exception for a site that agrees with the
/// default is never stored (the profile does not collect the hosts visited).
pub fn jit_navigation(ctx: &RequestContext, url: &str) {
    let Ok(url) = url::Url::parse(url) else {
        return;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    // The lock is not held across the CEF calls.
    let Some((global, here)) = JIT_CONFIG.read().ok().and_then(|g| {
        let config = g.as_ref()?;
        let global = config.get_bool(JIT);
        let here = config.get_for(JIT, Some(url.as_str())).as_bool();
        Some((global, here.unwrap_or(global)))
    }) else {
        return;
    };
    let setting = if here == global {
        ContentSettingValues::DEFAULT
    } else {
        value(here)
    };
    for site in jit_site_urls(&url) {
        let site = cef::CefString::from(site.as_str());
        ctx.set_content_setting(
            Some(&site),
            Some(&site),
            ContentSettingTypes::JAVASCRIPT_JIT,
            setting,
        );
    }
    if here != global {
        tracing::debug!(url = %url, "javascript jit: {}", if here { "on" } else { "off" });
    }
}

/// The URLs Chromium may look `url`'s JIT setting up by. A renderer serves a site (scheme
/// plus registrable domain, no port), or an origin once Chromium isolates one that has an
/// exception; the exception is stored per origin (`TOP_ORIGIN_ONLY_SCOPE`). Ermine has no
/// public-suffix list, so every parent domain of two labels or more stands in for the site.
pub fn jit_site_urls(url: &url::Url) -> Vec<String> {
    let scheme = url.scheme();
    let Some(host) = url.host() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(port) = url.port() {
        out.push(format!("{scheme}://{host}:{port}/"));
    }
    match host {
        url::Host::Domain(name) => {
            let labels: Vec<&str> = name.trim_end_matches('.').split('.').collect();
            for i in 0..labels.len() {
                if i == 0 || labels.len() - i >= 2 {
                    out.push(format!("{scheme}://{}/", labels[i..].join(".")));
                }
            }
        }
        ip => out.push(format!("{scheme}://{ip}/")),
    }
    out
}

/// `(pid, ppid, args)` rows -> the renderer processes descending from `root`.
///
/// macOS (and Linux without a zygote) names them `--type=renderer`. Linux forks renderers
/// from the sandboxed zygote without exec, so they keep its `--type=zygote` command line:
/// the zygote (a child of the browser without `--no-zygote-sandbox`) is the init of a PID
/// namespace, the zygote proper its child, and the renderers that one's children. So
/// below a sandboxed zygote, a process two or more levels down with no children is a
/// renderer (with none running yet, nothing is that deep, and the verdict waits).
pub fn renderers_below(root: u32, procs: &[(u32, u32, String)]) -> Vec<u32> {
    let args_of = |pid: u32| {
        procs
            .iter()
            .find(|p| p.0 == pid)
            .map_or("", |p| p.2.as_str())
    };
    let has = |args: &str, switch: &str| args.split([' ', '\0']).any(|a| a == switch);
    let children = |pid: u32| procs.iter().filter(move |p| p.1 == pid).map(|p| p.0);
    // (pid, depth below the nearest sandboxed zygote, if any)
    let mut family: Vec<(u32, Option<u32>)> = vec![(root, None)];
    let mut i = 0;
    while i < family.len() {
        let (parent, depth) = family[i];
        for child in children(parent) {
            if family.iter().any(|f| f.0 == child) {
                continue;
            }
            let args = args_of(child);
            let depth = match depth {
                Some(d) => Some(d + 1),
                None if parent == root
                    && has(args, "--type=zygote")
                    && !has(args, "--no-zygote-sandbox") =>
                {
                    Some(0)
                }
                None => None,
            };
            family.push((child, depth));
        }
        i += 1;
    }
    family[1..]
        .iter()
        .filter(|(pid, depth)| {
            has(args_of(*pid), "--type=renderer")
                || depth.is_some_and(|d| d >= 2 && children(*pid).next().is_none())
        })
        .map(|(pid, _)| *pid)
        .collect()
}

fn renderer_pids() -> Vec<u32> {
    renderers_below(std::process::id(), &processes())
}

#[cfg(target_os = "linux")]
fn processes() -> Vec<(u32, u32, String)> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.filter_map(|e| {
        let pid: u32 = e.ok()?.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // pid (comm) state ppid ...: comm may hold spaces and parentheses.
        let ppid = stat
            .rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        let args = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        Some((pid, ppid, args))
    })
    .collect()
}

#[cfg(not(target_os = "linux"))]
fn processes() -> Vec<(u32, u32, String)> {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,args="])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            Some((pid, ppid, it.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn probe(pid: u32) -> Probe {
    unsafe extern "C" {
        // libsystem_sandbox (part of libSystem): 1 when the process runs under a
        // Seatbelt profile. Chromium's own sandbox tests use it the same way.
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            kind: libc::c_int,
        ) -> libc::c_int;
    }
    match unsafe { sandbox_check(pid as libc::pid_t, std::ptr::null(), 0) } {
        1 => Probe::Sandboxed("seatbelt"),
        0 => Probe::NotSandboxed("no seatbelt profile".into()),
        _ => Probe::Unknown,
    }
}

#[cfg(target_os = "linux")]
fn probe(pid: u32) -> Probe {
    match std::fs::read_to_string(format!("/proc/{pid}/status")) {
        Ok(status) => linux_probe(&status),
        Err(_) => Probe::Unknown,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn probe(_pid: u32) -> Probe {
    Probe::Unknown
}

/// A renderer's `/proc/PID/status`: Chromium's Linux sandbox puts it in new user and PID
/// namespaces (`NSpid` lists more than one pid) under a seccomp-bpf filter (`Seccomp: 2`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn linux_probe(status: &str) -> Probe {
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .map(str::trim)
    };
    let nested_pid_ns = field("NSpid").is_some_and(|v| v.split_whitespace().count() > 1);
    let seccomp = field("Seccomp") == Some("2");
    match (nested_pid_ns, seccomp) {
        (true, true) => Probe::Sandboxed("namespaces + seccomp-bpf"),
        (false, true) => Probe::NotSandboxed("seccomp-bpf only, no namespace sandbox".into()),
        (_, false) => Probe::NotSandboxed("no seccomp-bpf filter".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jit_sites() {
        let sites = |u: &str| jit_site_urls(&url::Url::parse(u).unwrap());
        assert_eq!(
            sites("https://teams.microsoft.com/v2/?x=1"),
            ["https://teams.microsoft.com/", "https://microsoft.com/"]
        );
        assert_eq!(sites("https://github.com/"), ["https://github.com/"]);
        assert_eq!(
            sites("http://localhost:8790/jit.html"),
            ["http://localhost:8790/", "http://localhost/"]
        );
        assert_eq!(
            sites("http://127.0.0.1:8790/"),
            ["http://127.0.0.1:8790/", "http://127.0.0.1/"]
        );
        assert_eq!(sites("http://[::1]/"), ["http://[::1]/"]);
        assert_eq!(
            sites("https://a.b.example.co.uk/"),
            [
                "https://a.b.example.co.uk/",
                "https://b.example.co.uk/",
                "https://example.co.uk/",
                "https://co.uk/"
            ]
        );
        assert!(sites("data:text/html,x").is_empty());
    }

    #[test]
    fn renderers_are_found_below_the_browser_only() {
        let procs = vec![
            (10, 1, "ermine".into()),
            (11, 10, "ermine Helper --type=gpu-process".into()),
            (15, 10, "ermine Helper (Renderer) --type=renderer".into()),
            (20, 1, "other --type=renderer".into()),
        ];
        assert_eq!(renderers_below(10, &procs), vec![15]);
        assert!(renderers_below(99, &procs).is_empty());
    }

    #[test]
    fn linux_zygote_tree() {
        // As seen on Arch (1.1.2): renderers keep the zygote's command line.
        let z = "/b/ermine\0--type=zygote\0--enable-crash-reporter=,";
        let nz = "/b/ermine\0--type=zygote\0--no-zygote-sandbox";
        let mut procs: Vec<(u32, u32, String)> = vec![
            (31, 1, "bundle/ermine\0about:blank".into()),
            (58, 31, nz.into()),
            (59, 31, z.into()),
            (65, 59, z.into()),
            (10, 58, nz.into()),
            (13, 31, "/proc/self/exe\0--type=utility".into()),
        ];
        // No renderer yet: the zygote proper is a leaf, but only one level down.
        assert!(renderers_below(31, &procs).is_empty());
        procs.push((91, 65, z.into()));
        procs.push((62, 65, z.into()));
        assert_eq!(renderers_below(31, &procs), vec![91, 62]);
    }

    #[test]
    fn linux_status() {
        let sandboxed = "Name:\termine\nNSpid:\t4242\t3\nSeccomp:\t2\nSeccomp_filters:\t1\n";
        assert_eq!(
            linux_probe(sandboxed),
            Probe::Sandboxed("namespaces + seccomp-bpf")
        );
        assert!(matches!(
            linux_probe("NSpid:\t4242\nSeccomp:\t0\n"),
            Probe::NotSandboxed(_)
        ));
    }

    #[test]
    fn verdicts() {
        let on = Switches::default();
        let s = verdict(
            &on,
            &[(5, Probe::Sandboxed("seatbelt")), (6, Probe::Unknown)],
        );
        assert_eq!(
            s.line(),
            "sandbox: on (seatbelt, 1 renderer checked), site isolation: on (site-per-process)"
        );
        let s = verdict(
            &on,
            &[
                (5, Probe::Sandboxed("seatbelt")),
                (6, Probe::NotSandboxed("no seatbelt profile".into())),
            ],
        );
        assert_eq!(s.sandbox, Some(false));
        assert_eq!(s.sandbox_why, "renderer 6: no seatbelt profile");
        assert_eq!(verdict(&on, &[]).sandbox, None);
        let off = Switches {
            no_sandbox: true,
            site_isolation_off: Some("--disable-site-isolation-trials".into()),
        };
        let s = verdict(&off, &[(5, Probe::Sandboxed("seatbelt"))]);
        assert_eq!(s.sandbox, Some(false));
        assert!(!s.site_isolation);
        assert!(
            s.line()
                .contains("site isolation: off (--disable-site-isolation-trials)")
        );
    }

    #[test]
    fn site_isolation_switches() {
        let none = |_: &str| false;
        assert_eq!(site_isolation_off(none, "", ""), None);
        assert_eq!(
            site_isolation_off(none, "Foo,SitePerProcess", "").as_deref(),
            Some("--disable-features=SitePerProcess")
        );
        assert_eq!(
            site_isolation_off(|s| s == "single-process", "", "").as_deref(),
            Some("--single-process")
        );
        assert_eq!(
            site_isolation_off(|s| s == "process-per-site", "", ""),
            None
        );
        assert_eq!(site_isolation_off(none, "", "WebContentsForceDark"), None);
    }
}
