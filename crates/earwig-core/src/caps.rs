//! What this build, on this machine, can observe.

use serde::{Deserialize, Serialize};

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

/// Whether the current user can open `/dev/bpf0` for reading (what
/// `earwig install` grants).
fn bpf_readable() -> bool {
    std::fs::File::open("/dev/bpf0").is_ok()
}

/// Detect what can be observed. Cheap: checks for tools and devices only.
pub fn capabilities() -> Capabilities {
    let nettop = tool(crate::platform::NETTOP);
    let log = tool(crate::platform::LOG);
    let mut features = vec![
        FeatureStatus {
            feature: Feature::Connections,
            available: true,
            detail: if nettop {
                "per-process socket polling via nettop".into()
            } else {
                "per-process socket polling via libproc".into()
            },
        },
        FeatureStatus {
            feature: Feature::ByteCounts,
            available: nettop,
            detail: if nettop {
                "per-socket counters from nettop".into()
            } else {
                format!("{} not found", crate::platform::NETTOP)
            },
        },
        FeatureStatus {
            feature: Feature::ReverseDns,
            available: true,
            detail: "remote IPs named by reverse DNS; names the app actually asked for need packet capture".into(),
        },
        FeatureStatus {
            feature: Feature::LogFiles,
            available: true,
            detail: "log-like files the process has open are tailed".into(),
        },
        FeatureStatus {
            feature: Feature::UnifiedLog,
            available: log,
            detail: if log {
                "log stream --process <pid> when the process has no log files".into()
            } else {
                format!("{} not found", crate::platform::LOG)
            },
        },
        FeatureStatus {
            feature: Feature::ProcessOutput,
            available: true,
            detail: "captured for processes started with `earwig run`".into(),
        },
    ];

    let capture_reason = if !cfg!(feature = "pcap") {
        "this build has no packet capture (cargo feature `pcap` is off; capture arrives in a later phase)"
    } else {
        "packet capture backend arrives in a later phase"
    };
    let capture_reason = if bpf_readable() {
        capture_reason.to_string()
    } else {
        format!(
            "{capture_reason}; /dev/bpf* is not readable by this user (`earwig install`, also a later phase, will grant it once)"
        )
    };
    for f in [Feature::PacketCapture, Feature::TlsSni, Feature::HttpDecode] {
        features.push(FeatureStatus {
            feature: f,
            available: false,
            detail: capture_reason.clone(),
        });
    }
    for f in [Feature::Profiling, Feature::Heap] {
        features.push(FeatureStatus {
            feature: f,
            available: false,
            detail: "arrives in a later phase".into(),
        });
    }

    let mode = if features
        .iter()
        .any(|s| s.feature == Feature::PacketCapture && s.available)
    {
        Mode::Full
    } else {
        Mode::Reduced
    };
    let missing: Vec<&str> = features
        .iter()
        .filter(|s| !s.available)
        .map(|s| s.feature.label())
        .collect();
    let summary = match mode {
        Mode::Full => "full mode".to_string(),
        Mode::Reduced if missing.is_empty() => "reduced mode".to_string(),
        Mode::Reduced => format!("reduced mode: no {}", missing.join(", ")),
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

    #[test]
    fn reduced_without_capture_and_says_why() {
        let c = capabilities();
        assert_eq!(c.mode, Mode::Reduced);
        assert!(!c.has(Feature::PacketCapture));
        assert!(c.has(Feature::Connections));
        assert!(c.summary.contains("packet capture"));
        let pc = c
            .features
            .iter()
            .find(|s| s.feature == Feature::PacketCapture)
            .unwrap();
        assert!(pc.detail.contains("pcap"), "{}", pc.detail);
    }
}
