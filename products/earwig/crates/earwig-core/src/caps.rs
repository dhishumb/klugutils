//! What this build, on this machine, can observe.

use serde::{Deserialize, Serialize};

use crate::install::{self, InstallStatus};
use crate::platform::{self, BpfProbe};

/// Full mode has packet capture; reduced mode works without any
/// privileges and observes sockets, logs and processes only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Full,
    Reduced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Feature {
    /// Sockets of the process, polled (no privileges needed).
    Connections,
    /// Per-socket bytes in/out.
    ByteCounts,
    /// Reverse DNS names for remote addresses.
    ReverseDns,
    /// Log files the process has open.
    LogFiles,
    /// The macOS unified log for the process.
    UnifiedLog,
    /// stdout/stderr of processes launched by earwig.
    ProcessOutput,
    /// Packet capture: flows with payloads (Traffic tab).
    PacketCapture,
    /// Hostnames from TLS ClientHello SNI and sniffed DNS answers.
    TlsSni,
    /// Plaintext HTTP/1.x decoding.
    HttpDecode,
    /// Sampling profiler (per-function time, call tree).
    Profiling,
    /// Heap summary and growth.
    Heap,
    /// Leaked memory (`leaks`, on demand).
    Leaks,
    /// Allocation call sites (MallocStackLogging + `malloc_history`).
    AllocationSites,
    /// JavaScript functions and JS heap of Node processes (inspector).
    NodeProfiling,
    /// Python functions and memory (earwig's agent, for programs earwig
    /// starts).
    PythonProfiling,
    /// HTTPS contents through earwig's opt-in local decrypting proxy
    /// (`earwig run --proxy`).
    HttpsProxy,
    /// HTTP/2 streams: cleartext h2c from packet capture, or decrypted
    /// HTTPS from the proxy.
    Http2Decode,
    /// gRPC calls (service, method, status, messages) on HTTP/2.
    GrpcDecode,
    /// Requests and responses read inside programs earwig starts (the
    /// interposer; no capture, no proxy, no root).
    InProcessTraffic,
    /// A feature this version of earwig-core does not know.
    #[serde(other)]
    Unknown,
}

impl Feature {
    pub fn label(self) -> &'static str {
        match self {
            Feature::Connections => "connections",
            Feature::ByteCounts => "bytes in/out",
            Feature::ReverseDns => "reverse DNS",
            Feature::LogFiles => "log files",
            Feature::UnifiedLog => "unified log",
            Feature::ProcessOutput => "stdout/stderr (earwig run)",
            Feature::PacketCapture => "packet capture",
            Feature::TlsSni => "TLS SNI / DNS hostnames",
            Feature::HttpDecode => "HTTP decode",
            Feature::Profiling => "profiling",
            Feature::Heap => "heap analysis",
            Feature::Leaks => "leak check",
            Feature::AllocationSites => "allocation sites",
            Feature::NodeProfiling => "Node (JS) profiling",
            Feature::PythonProfiling => "Python profiling",
            Feature::HttpsProxy => "HTTPS decryption proxy",
            Feature::Http2Decode => "HTTP/2 decode",
            Feature::GrpcDecode => "gRPC decode",
            Feature::InProcessTraffic => "requests in-process",
            Feature::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureStatus {
    pub feature: Feature,
    pub available: bool,
    /// How it works, or why it is unavailable.
    pub detail: String,
    /// What to do to make an unavailable feature available.
    #[serde(default)]
    pub fix: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub mode: Mode,
    pub features: Vec<FeatureStatus>,
    /// One line for a status bar: which mode and what is missing.
    pub summary: String,
}

impl Capabilities {
    pub fn has(&self, f: Feature) -> bool {
        self.features.iter().any(|s| s.feature == f && s.available)
    }

    pub fn missing(&self) -> impl Iterator<Item = &FeatureStatus> {
        self.features.iter().filter(|s| !s.available)
    }
}

fn tool(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

/// Whether packet capture can run, and if not, why.
#[derive(Clone, Debug)]
pub struct CaptureCheck {
    /// Built with the `pcap` cargo feature.
    pub built: bool,
    pub probe: BpfProbe,
    /// Install state, when the devices are not readable.
    pub install: Option<InstallStatus>,
}

impl CaptureCheck {
    /// Check this build on this machine. Runs `dscl`/`launchctl` only when
    /// the BPF devices cannot be opened (to say why).
    pub fn detect() -> CaptureCheck {
        let probe = platform::bpf_probe();
        let install = (!install::probe_ok(&probe)).then(|| install::status(None));
        CaptureCheck {
            built: cfg!(feature = "pcap"),
            probe,
            install,
        }
    }

    pub fn usable(&self) -> bool {
        self.built && install::probe_ok(&self.probe)
    }

    /// Why capture is unavailable, and the fix; `None` when usable.
    pub fn problem(&self) -> Option<(String, String)> {
        if self.usable() {
            return None;
        }
        let mut why = Vec::new();
        let mut fix = Vec::new();
        if !self.built {
            why.push("this build has no packet capture (cargo feature `pcap` is off)".to_string());
            fix.push(
                "build earwig with `--features pcap` (the default for the earwig app)".to_string(),
            );
        }
        match &self.probe {
            BpfProbe::Readable(_) | BpfProbe::Busy => {}
            BpfProbe::Unsupported => {
                why.push("packet capture is supported on macOS and Linux only".to_string());
            }
            BpfProbe::NoDevices => why.push("no /dev/bpf* devices".to_string()),
            BpfProbe::Denied => {
                match &self.install {
                    Some(st) => why.push(st.summary.clone()),
                    None if LINUX => why.push(
                        "this user may not open raw sockets, and earwig's capture helper is not set up"
                            .to_string(),
                    ),
                    None => why.push("/dev/bpf* is not readable by this user".to_string()),
                }
                fix.push(
                    self.install
                        .as_ref()
                        .and_then(|s| s.next_step.clone())
                        .unwrap_or_else(|| "run `earwig install` (one-time sudo)".to_string()),
                );
            }
        }
        Some((why.join("; "), fix.join("; then ")))
    }
}

/// Which profiling tools this machine has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileTools {
    pub sample: bool,
    pub heap: bool,
    pub vmmap: bool,
    pub leaks: bool,
    pub malloc_history: bool,
    /// `py-spy` on `PATH`.
    pub py_spy: Option<String>,
    /// earwig runs as root.
    pub root: bool,
}

impl ProfileTools {
    pub fn detect() -> ProfileTools {
        use crate::platform::{HEAP, LEAKS, MALLOC_HISTORY, SAMPLE, VMMAP};
        let spy = crate::profile::python::detect();
        ProfileTools {
            sample: tool(SAMPLE),
            heap: tool(HEAP),
            vmmap: tool(VMMAP),
            leaks: tool(LEAKS),
            malloc_history: tool(MALLOC_HISTORY),
            py_spy: spy.path,
            root: spy.root,
        }
    }
}

/// Detect what can be observed. Cheap: checks for tools and devices
/// (plus `dscl` and `launchctl` when packet capture is not available, to
/// say why).
pub fn capabilities() -> Capabilities {
    build(
        !LINUX && tool(crate::platform::NETTOP),
        !LINUX && tool(crate::platform::LOG),
        &CaptureCheck::detect(),
        &ProfileTools::detect(),
    )
}

/// The report is for Linux: its own words where macOS's tools have no
/// counterpart there.
const LINUX: bool = cfg!(target_os = "linux");

const MACOS_TOOLS_FIX: &str = "these tools ship with macOS in /usr/bin; profiling is macOS-only";

/// What Linux has instead of macOS's profiling tools: plain words, no fix
/// to suggest.
fn linux_profile_features() -> Vec<FeatureStatus> {
    let not = |feature, what: &str| FeatureStatus {
        feature,
        available: false,
        detail: format!("not available on Linux ({what} is a macOS tool)"),
        fix: None,
    };
    vec![
        not(Feature::Profiling, "native sampling with /usr/bin/sample"),
        not(Feature::Heap, "heap and vmmap"),
        not(Feature::Leaks, "leaks"),
        not(Feature::AllocationSites, "malloc_history"),
        FeatureStatus {
            feature: Feature::NodeProfiling,
            available: true,
            detail: "JavaScript CPU profile and JS heap over the inspector protocol, when node runs with --inspect (`earwig run --node-inspect` adds it); native sampling is not available on Linux"
                .into(),
            fix: None,
        },
        FeatureStatus {
            feature: Feature::PythonProfiling,
            available: true,
            detail: "Python functions (sampled Python stacks) and memory (tracemalloc) for Python programs started or restarted under earwig, through earwig's agent (standard library only, Python 3.8+); a Python process earwig did not start shows nothing until you restart it under earwig"
                .into(),
            fix: None,
        },
    ]
}

fn profile_features(t: &ProfileTools, linux: bool) -> Vec<FeatureStatus> {
    if linux {
        return linux_profile_features();
    }
    let status = |feature, available: bool, detail: String, fix: Option<String>| FeatureStatus {
        feature,
        available,
        detail,
        fix: if available { None } else { fix },
    };
    vec![
        status(
            Feature::Profiling,
            t.sample,
            if t.sample {
                "sampled with /usr/bin/sample: stack snapshots every 1 ms (statistics, not exact tracing); processes you own, best with debug info or a dSYM"
                    .into()
            } else {
                format!("{} not found", crate::platform::SAMPLE)
            },
            Some(MACOS_TOOLS_FIX.into()),
        ),
        status(
            Feature::Heap,
            t.heap || t.vmmap,
            if t.heap || t.vmmap {
                "heap and vmmap --summary polled while heap polling is on (each poll pauses the target briefly)".into()
            } else {
                format!("{} and {} not found", crate::platform::HEAP, crate::platform::VMMAP)
            },
            Some(MACOS_TOOLS_FIX.into()),
        ),
        status(
            Feature::Leaks,
            t.leaks,
            if t.leaks {
                "leaks, on demand; allocation stacks when the process runs with MallocStackLogging".into()
            } else {
                format!("{} not found", crate::platform::LEAKS)
            },
            Some(MACOS_TOOLS_FIX.into()),
        ),
        status(
            Feature::AllocationSites,
            t.malloc_history,
            if t.malloc_history {
                "malloc_history call trees, for processes started with `earwig run --malloc-stacks` (MallocStackLogging, which slows the process)"
                    .into()
            } else {
                format!("{} not found", crate::platform::MALLOC_HISTORY)
            },
            Some(MACOS_TOOLS_FIX.into()),
        ),
        status(
            Feature::NodeProfiling,
            true,
            "JavaScript CPU profile and JS heap over the inspector protocol, when node runs with --inspect (`earwig run --node-inspect` adds it); otherwise node is sampled natively"
                .into(),
            None,
        ),
        status(
            Feature::PythonProfiling,
            true,
            "Python functions (sampled Python stacks) and memory (tracemalloc) for Python programs started or restarted under earwig, through earwig's agent (standard library only, Python 3.8+); a Python process earwig did not start is sampled natively (interpreter frames) until you restart it under earwig"
                .into(),
            None,
        ),
    ]
}

/// HTTPS proxy, HTTP/2 and gRPC: from capture (cleartext) and/or the
/// proxy (decrypted).
fn decode_features(capture: bool, proxy: bool) -> Vec<FeatureStatus> {
    const PROXY_FIX: &str =
        "build earwig-core with `--features proxy` (the default for the earwig app)";
    let sources = match (capture, proxy) {
        (true, true) => {
            "cleartext (h2c) from packet capture, and HTTPS launched with `earwig run --proxy`"
        }
        (true, false) => "cleartext (h2c) from packet capture only; this build has no HTTPS proxy",
        (false, true) => {
            "HTTPS launched with `earwig run --proxy` only; cleartext h2c needs packet capture"
        }
        (false, false) => {
            "needs packet capture (cleartext h2c) or the HTTPS proxy, and this build or machine has neither"
        }
    };
    let any = capture || proxy;
    let fix = (!any).then(|| format!("{PROXY_FIX}, or enable packet capture (`earwig install`)"));
    vec![
        FeatureStatus {
            feature: Feature::HttpsProxy,
            available: proxy,
            detail: if proxy {
                "opt-in local proxy on 127.0.0.1: `earwig run --proxy -- <cmd>` gives only that program proxy and CA variables (system trust is never changed); attached processes cannot be redirected; pinned hosts are reported and can be passed through".into()
            } else {
                "this build has no HTTPS proxy (cargo feature `proxy` is off); HTTPS contents stay encrypted".into()
            },
            fix: (!proxy).then(|| PROXY_FIX.to_string()),
        },
        FeatureStatus {
            feature: Feature::Http2Decode,
            available: any,
            detail: format!(
                "HTTP/2 streams (HPACK headers, trailers, body preview, resets), one row per stream: {sources}"
            ),
            fix: fix.clone(),
        },
        FeatureStatus {
            feature: Feature::GrpcDecode,
            available: any,
            detail: format!(
                "gRPC service/method, status, message counts and sizes, best-effort schema-less protobuf view: {sources}"
            ),
            fix,
        },
    ]
}

/// In-process capture (the interposer), when this build has it.
fn inproc_feature(linux: bool) -> FeatureStatus {
    // Linux never builds the interposer (a macOS library).
    if linux {
        return FeatureStatus {
            feature: Feature::InProcessTraffic,
            available: false,
            detail: "not available on Linux (the interposer is a macOS library); requests of programs earwig starts are seen through packet capture, the tap or the HTTPS proxy, and Python programs still get earwig's agent".into(),
            fix: None,
        };
    }
    let built = crate::inproc::interposer_built();
    FeatureStatus {
        feature: Feature::InProcessTraffic,
        available: built,
        detail: if built {
            "for programs started or restarted under earwig: requests and responses on the app's own ports and its plain-HTTP calls, read inside the program (DYLD_INSERT_LIBRARIES); no root. macOS-protected programs (/usr/bin, /bin/sh) and hardened-runtime programs ignore it; HTTPS stays encrypted (use the proxy)".into()
        } else if cfg!(earwig_interposer_no_clang) {
            "this build has no interposer: no clang was found when it was built".into()
        } else {
            "this build has no interposer (cargo feature `interpose`, macOS only)".into()
        },
        fix: (!built).then(|| {
            "build with the `interpose` feature on macOS (the earwig app has it; earwig-core leaves it off by default) and Xcode's command line tools for clang".to_string()
        }),
    }
}

/// The capability report for the given tools and capture check.
pub fn build(
    nettop: bool,
    log: bool,
    capture: &CaptureCheck,
    profile: &ProfileTools,
) -> Capabilities {
    build_on(LINUX, nettop, log, capture, profile)
}

/// [`build`], in Linux's words when `linux`.
fn build_on(
    linux: bool,
    nettop: bool,
    log: bool,
    capture: &CaptureCheck,
    profile: &ProfileTools,
) -> Capabilities {
    let ok = |feature, detail: &str| FeatureStatus {
        feature,
        available: true,
        detail: detail.to_string(),
        fix: None,
    };
    let mut features = vec![
        ok(
            Feature::Connections,
            if nettop {
                "per-process socket polling via nettop"
            } else if linux {
                "per-process socket polling via /proc"
            } else {
                "per-process socket polling via libproc"
            },
        ),
        FeatureStatus {
            feature: Feature::ByteCounts,
            available: nettop || capture.usable(),
            detail: if nettop {
                "per-socket counters from nettop".into()
            } else if capture.usable() {
                "payload bytes counted by packet capture".into()
            } else if linux {
                "per-socket counters (nettop) are not available on Linux; packet capture counts payload bytes".into()
            } else {
                format!("{} not found", crate::platform::NETTOP)
            },
            fix: None,
        },
        ok(
            Feature::ReverseDns,
            "remote IPs named by reverse DNS when nothing better is known",
        ),
        ok(
            Feature::LogFiles,
            "log-like files the process has open are tailed",
        ),
        FeatureStatus {
            feature: Feature::UnifiedLog,
            available: log,
            detail: if log {
                "log stream --process <pid> when the process has no log files".into()
            } else if linux {
                "not available on Linux (the unified log is macOS's); log files and the output of programs earwig starts are read".into()
            } else {
                format!("{} not found", crate::platform::LOG)
            },
            fix: None,
        },
        ok(
            Feature::ProcessOutput,
            "captured for processes started with `earwig run`",
        ),
    ];

    let (why, fix) = match capture.problem() {
        Some((w, f)) => (Some(w), Some(f).filter(|f| !f.is_empty())),
        None => (None, None),
    };
    let packet_capture = match &capture.probe {
        BpfProbe::Readable(how) if linux && how.as_str() == crate::install::HELPER => {
            "libpcap on lo and the default interface, through earwig's capture helper; packets attributed to the process by its sockets"
        }
        _ if linux => {
            "libpcap on lo and the default interface; packets attributed to the process by its sockets"
        }
        _ => {
            "libpcap on lo0 and the default interface; packets attributed to the process by its sockets"
        }
    };
    for (f, what) in [
        (Feature::PacketCapture, packet_capture),
        (
            Feature::TlsSni,
            "hostnames from TLS ClientHello SNI, HTTP Host headers and sniffed DNS answers",
        ),
        (
            Feature::HttpDecode,
            "plaintext HTTP/1.x requests and responses (headers, status, sizes, timing, body preview)",
        ),
    ] {
        features.push(FeatureStatus {
            feature: f,
            available: why.is_none(),
            detail: why.clone().unwrap_or_else(|| what.to_string()),
            fix: fix.clone(),
        });
    }
    features.push(inproc_feature(linux));
    features.extend(decode_features(why.is_none(), cfg!(feature = "proxy")));
    features.extend(profile_features(profile, linux));

    let mode = if why.is_none() {
        Mode::Full
    } else {
        Mode::Reduced
    };
    // The mode is about packet capture; other features say their own fix.
    let capture_features = [Feature::PacketCapture, Feature::TlsSni, Feature::HttpDecode];
    let missing: Vec<&str> = features
        .iter()
        .filter(|s| !s.available && s.fix.is_some() && capture_features.contains(&s.feature))
        .map(|s| s.feature.label())
        .collect();
    let summary = match (mode, &fix) {
        (Mode::Full, _) => "full mode: packet capture on".to_string(),
        (Mode::Reduced, _) if missing.is_empty() => "reduced mode".to_string(),
        (Mode::Reduced, Some(fix)) => {
            format!("reduced mode: no {}; to enable: {fix}", missing.join(", "))
        }
        (Mode::Reduced, None) => format!("reduced mode: no {}", missing.join(", ")),
    };
    Capabilities {
        mode,
        features,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::{InstallFacts, assess};

    fn check(built: bool, probe: BpfProbe, facts: Option<InstallFacts>) -> CaptureCheck {
        CaptureCheck {
            built,
            probe,
            install: facts.as_ref().map(assess),
        }
    }

    fn tools() -> ProfileTools {
        ProfileTools {
            sample: true,
            heap: true,
            vmmap: true,
            leaks: true,
            malloc_history: true,
            py_spy: None,
            root: false,
        }
    }

    fn build(nettop: bool, log: bool, capture: &CaptureCheck) -> Capabilities {
        super::build_on(false, nettop, log, capture, &tools())
    }

    fn pc(c: &Capabilities) -> &FeatureStatus {
        c.features
            .iter()
            .find(|s| s.feature == Feature::PacketCapture)
            .unwrap()
    }

    #[test]
    fn decode_features_say_where_they_come_from() {
        let f = |c, p| super::decode_features(c, p);
        let get = |v: &[FeatureStatus], k| v.iter().find(|s| s.feature == k).unwrap().clone();
        let both = f(true, true);
        assert!(both.iter().all(|s| s.available && s.fix.is_none()));
        let proxy_only = f(false, true);
        assert!(
            get(&proxy_only, Feature::Http2Decode)
                .detail
                .contains("only")
        );
        let none = f(false, false);
        assert!(none.iter().all(|s| !s.available && s.fix.is_some()));
        assert!(
            get(&f(true, false), Feature::HttpsProxy)
                .fix
                .unwrap()
                .contains("--features proxy")
        );
        assert!(
            get(&both, Feature::HttpsProxy)
                .detail
                .contains("never changed")
        );
        // Labels and JSON names.
        assert_eq!(Feature::GrpcDecode.label(), "gRPC decode");
        assert_eq!(
            serde_json::to_string(&Feature::HttpsProxy).unwrap(),
            "\"https_proxy\""
        );
        assert_eq!(
            serde_json::to_string(&Feature::Http2Decode).unwrap(),
            "\"http2_decode\""
        );
    }

    #[test]
    fn full_when_built_and_a_device_opens() {
        for probe in [BpfProbe::Readable("/dev/bpf0".into()), BpfProbe::Busy] {
            let c = build(true, true, &check(true, probe, None));
            assert_eq!(c.mode, Mode::Full);
            assert!(c.has(Feature::PacketCapture) && c.has(Feature::HttpDecode));
            assert!(pc(&c).fix.is_none());
            assert_eq!(c.summary, "full mode: packet capture on");
        }
    }

    #[test]
    fn reduced_without_permission_says_run_install() {
        let facts = InstallFacts {
            user: "alice".into(),
            ..Default::default()
        };
        let c = build(true, true, &check(true, BpfProbe::Denied, Some(facts)));
        assert_eq!(c.mode, Mode::Reduced);
        assert!(!c.has(Feature::TlsSni));
        assert!(c.has(Feature::Connections) && c.has(Feature::ByteCounts));
        assert!(
            pc(&c).detail.contains("not readable by alice"),
            "{}",
            pc(&c).detail
        );
        assert!(pc(&c).fix.as_deref().unwrap().contains("earwig install"));
        assert!(c.summary.contains("packet capture"), "{}", c.summary);
        assert!(c.summary.contains("earwig install"), "{}", c.summary);
    }

    #[test]
    fn reduced_after_install_says_log_out() {
        let facts = InstallFacts {
            user: "alice".into(),
            group_gid: Some(501),
            user_in_group: true,
            boot_script_installed: true,
            plist_installed: true,
            daemon_loaded: true,
            devices_group_readable: true,
            ..Default::default()
        };
        let c = build(true, true, &check(true, BpfProbe::Denied, Some(facts)));
        assert!(pc(&c).fix.as_deref().unwrap().contains("log out"));
    }

    #[test]
    fn reduced_without_the_feature_says_rebuild() {
        let c = build(
            true,
            true,
            &check(false, BpfProbe::Readable("/dev/bpf0".into()), None),
        );
        assert_eq!(c.mode, Mode::Reduced);
        assert!(pc(&c).detail.contains("`pcap`"));
        assert!(pc(&c).fix.as_deref().unwrap().contains("--features pcap"));
        // Both problems at once: both fixes, in order.
        let c = build(true, true, &check(false, BpfProbe::Denied, None));
        let fix = pc(&c).fix.clone().unwrap();
        assert!(
            fix.contains("--features pcap") && fix.contains("earwig install"),
            "{fix}"
        );
    }

    #[test]
    fn profiling_features_say_why_and_how() {
        let check = check(true, BpfProbe::Readable("/dev/bpf0".into()), None);
        let c = build(true, true, &check);
        assert!(
            c.has(Feature::Profiling) && c.has(Feature::Heap) && c.has(Feature::AllocationSites)
        );
        assert!(c.has(Feature::NodeProfiling));
        let py = c
            .features
            .iter()
            .find(|f| f.feature == Feature::PythonProfiling)
            .unwrap();
        assert!(
            py.available && py.detail.contains("under earwig"),
            "{}",
            py.detail
        );
        let ip = c
            .features
            .iter()
            .find(|f| f.feature == Feature::InProcessTraffic)
            .unwrap();
        assert_eq!(ip.available, crate::inproc::interposer_built());
        assert!(ip.detail.contains("DYLD_INSERT_LIBRARIES") || ip.fix.is_some());
        let none = ProfileTools {
            py_spy: Some("/x/py-spy".into()),
            ..Default::default()
        };
        let c = super::build_on(false, true, true, &check, &none);
        let prof = c
            .features
            .iter()
            .find(|f| f.feature == Feature::Profiling)
            .unwrap();
        assert!(!prof.available && prof.fix.is_some());
        let py = c
            .features
            .iter()
            .find(|f| f.feature == Feature::PythonProfiling)
            .unwrap();
        assert!(py.detail.contains("restart"), "{}", py.detail);
        // Readable text: no stray runs of spaces from line continuations.
        for f in &c.features {
            assert!(!f.detail.contains("  "), "{:?}", f.detail);
        }
        // Profiling problems do not change the capture mode line.
        assert_eq!(c.summary, "full mode: packet capture on");
        // Features from a newer producer still parse.
        let f: Feature = serde_json::from_str("\"gpu_profiling\"").unwrap();
        assert_eq!(f, Feature::Unknown);
    }

    #[test]
    fn detection_on_this_machine_is_consistent() {
        let c = capabilities();
        assert_eq!(c.mode == Mode::Full, c.has(Feature::PacketCapture));
        if c.mode == Mode::Reduced {
            assert!(
                pc(&c).fix.is_some() || cfg!(not(any(target_os = "macos", target_os = "linux")))
            );
        }
    }

    #[test]
    fn linux_says_what_is_not_there_in_plain_words() {
        let linux_facts = InstallFacts {
            user: "alice".into(),
            os: "linux".into(),
            ..Default::default()
        };
        let denied = check(true, BpfProbe::Denied, Some(linux_facts));
        let c = super::build_on(true, false, false, &denied, &ProfileTools::default());
        assert_eq!(c.mode, Mode::Reduced);
        let get = |f| c.features.iter().find(|s| s.feature == f).unwrap();
        assert!(get(Feature::Connections).detail.contains("/proc"));
        assert!(
            pc(&c).detail.contains("raw-socket capability"),
            "{}",
            pc(&c).detail
        );
        assert!(pc(&c).fix.as_deref().unwrap().contains("earwig install"));
        assert!(c.summary.contains("earwig install"), "{}", c.summary);
        for f in [
            Feature::UnifiedLog,
            Feature::Profiling,
            Feature::Heap,
            Feature::Leaks,
            Feature::AllocationSites,
            Feature::InProcessTraffic,
        ] {
            let s = get(f);
            assert!(!s.available, "{f:?}");
            assert!(
                s.detail.contains("not available on Linux"),
                "{f:?}: {}",
                s.detail
            );
            // Nothing to fix: no "to enable" line that cannot be followed.
            assert!(s.fix.is_none(), "{f:?}");
        }
        assert!(
            get(Feature::ByteCounts)
                .detail
                .contains("not available on Linux")
        );
        assert!(get(Feature::PythonProfiling).available);
        assert!(get(Feature::NodeProfiling).available);
        assert!(
            !get(Feature::NodeProfiling)
                .detail
                .contains("/usr/bin/sample")
        );
        // Through the helper: full mode, and it says how.
        let helper = check(
            true,
            BpfProbe::Readable(crate::install::HELPER.into()),
            None,
        );
        let c = super::build_on(true, false, false, &helper, &ProfileTools::default());
        assert_eq!(c.mode, Mode::Full);
        assert!(
            pc(&c).detail.contains("capture helper"),
            "{}",
            pc(&c).detail
        );
        assert!(pc(&c).detail.contains("lo and"));
        for f in &c.features {
            assert!(!f.detail.contains("  "), "{:?}", f.detail);
        }
    }
}
