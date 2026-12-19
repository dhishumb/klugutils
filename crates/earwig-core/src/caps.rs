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
                why.push("packet capture is supported on macOS only".to_string());
            }
            BpfProbe::NoDevices => why.push("no /dev/bpf* devices".to_string()),
            BpfProbe::Denied => {
                match &self.install {
                    Some(st) => why.push(st.summary.clone()),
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

/// Detect what can be observed. Cheap: checks for tools and devices
/// (plus `dscl` and `launchctl` when packet capture is not available, to
/// say why).
pub fn capabilities() -> Capabilities {
    build(
        tool(crate::platform::NETTOP),
        tool(crate::platform::LOG),
        &CaptureCheck::detect(),
    )
}

/// The capability report for the given tools and capture check.
pub fn build(nettop: bool, log: bool, capture: &CaptureCheck) -> Capabilities {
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
    for (f, what) in [
        (
            Feature::PacketCapture,
            "libpcap on lo0 and the default interface; packets attributed to the process by its sockets",
        ),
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
    for f in [Feature::Profiling, Feature::Heap] {
        features.push(FeatureStatus {
            feature: f,
            available: false,
            detail: "arrives in a later phase".into(),
            fix: None,
        });
    }

    let mode = if why.is_none() {
        Mode::Full
    } else {
        Mode::Reduced
    };
    let missing: Vec<&str> = features
        .iter()
        .filter(|s| !s.available && s.fix.is_some())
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

    fn pc(c: &Capabilities) -> &FeatureStatus {
        c.features
            .iter()
            .find(|s| s.feature == Feature::PacketCapture)
            .unwrap()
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
    fn detection_on_this_machine_is_consistent() {
        let c = capabilities();
        assert_eq!(c.mode == Mode::Full, c.has(Feature::PacketCapture));
        if c.mode == Mode::Reduced {
            assert!(pc(&c).fix.is_some() || cfg!(not(target_os = "macos")));
        }
    }
}
