//! The browser's start: its milestones in the log, and a watchdog that ends a start that
//! never got there.
//!
//! A start is done when Chromium's context is up (`CefReady`), the first browser exists
//! (`BrowserEvent::Created`) and the window has drawn its first frame. Each milestone is
//! one line in the log (target [`crate::NOTICE`], on without `RUST_LOG`), so a start that
//! stalls says where. If the three are not reached within [`BOUND`] the watchdog logs which
//! are missing, asks for an orderly quit, and ends the process [`QUIT_GRACE`] later if that
//! did not finish (exit status [`EXIT_STATUS`]): a browser never sits half-started with an
//! empty window. The bound sits above the store's own 30 s wait on the main thread
//! (`store::OPEN_WAIT`), which a start may legitimately spend.
//! `ERMINE_STARTUP_TIMEOUT=SECONDS` changes the bound; `0` turns the watchdog off. A
//! hidden start (`ermine --hidden`) opens no page and draws no frame until it is shown, so
//! it waives those two ([`waive`]) and is watched for Chromium only.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// A milestone of the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Chromium's browser context is initialized (`on_context_initialized`).
    CefReady,
    /// The first browser (the first tab's page) was created.
    Browser,
    /// The window drew its first frame (the chrome: tab bar and statusbar).
    Frame,
}

impl Stage {
    const ALL: [Stage; 3] = [Stage::CefReady, Stage::Browser, Stage::Frame];

    fn bit(self) -> u8 {
        match self {
            Stage::CefReady => 1,
            Stage::Browser => 2,
            Stage::Frame => 4,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Stage::CefReady => "Chromium started",
            Stage::Browser => "the first page was created",
            Stage::Frame => "the window drew its first frame",
        }
    }
}

/// How long a start may take before the watchdog ends it.
pub const BOUND: Duration = Duration::from_secs(40);
/// How long the orderly quit the watchdog asks for may take.
pub const QUIT_GRACE: Duration = Duration::from_secs(5);
/// The exit status of a start the watchdog ended.
pub const EXIT_STATUS: i32 = 3;

static REACHED: AtomicU8 = AtomicU8::new(0);
/// Milestones this start does not wait for (a hidden start: no page, no frame).
static WAIVED: AtomicU8 = AtomicU8::new(0);
static FIRED: AtomicBool = AtomicBool::new(false);
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// The process start, as the milestones count it (set by [`watch`], else the first call).
fn started() -> Instant {
    *STARTED.get_or_init(Instant::now)
}

/// Mark the start of the browser process: milestones count from here.
pub fn begin() {
    let _ = started();
}

/// Record a milestone (each is logged once).
pub fn reached(stage: Stage) {
    let before = REACHED.fetch_or(stage.bit(), Ordering::AcqRel);
    if before & stage.bit() == 0 {
        tracing::info!(
            target: crate::NOTICE,
            elapsed_ms = started().elapsed().as_millis() as u64,
            "startup: {}",
            stage.describe()
        );
    }
}

/// A start that does not reach `stages` until later, if ever (`ermine --hidden`): the
/// watchdog does not wait for them. They are still logged when reached.
pub fn waive(stages: &[Stage]) {
    for s in stages {
        WAIVED.fetch_or(s.bit(), Ordering::AcqRel);
    }
}

/// What the watchdog counts as done: the milestones reached and those waived.
fn done() -> u8 {
    REACHED.load(Ordering::Acquire) | WAIVED.load(Ordering::Acquire)
}

/// The milestones not in `reached` (a bit set of [`Stage::bit`]s), in order.
pub fn missing(reached: u8) -> Vec<Stage> {
    Stage::ALL
        .into_iter()
        .filter(|s| reached & s.bit() == 0)
        .collect()
}

/// The watchdog's bound from `ERMINE_STARTUP_TIMEOUT` (seconds; `0` = off), else [`BOUND`].
pub fn bound_from(var: Option<&str>) -> Option<Duration> {
    match var.map(str::trim).filter(|v| !v.is_empty()) {
        None => Some(BOUND),
        Some(v) => match v.parse::<u64>() {
            Ok(0) => None,
            Ok(n) => Some(Duration::from_secs(n)),
            Err(_) => Some(BOUND),
        },
    }
}

/// The line the watchdog logs before it ends the start.
pub fn verdict(missing: &[Stage], bound: Duration) -> String {
    let what: Vec<&str> = missing.iter().map(|s| s.describe()).collect();
    format!(
        "startup: not done after {} s (not yet: {}); quitting so no half-started window stays \
         up. The log above says how far it got; `ermine -f` in a terminal shows the same live",
        bound.as_secs(),
        what.join(", ")
    )
}

/// Whether the watchdog ended this start (`main` then exits with [`EXIT_STATUS`]).
pub fn fired() -> bool {
    FIRED.load(Ordering::Acquire)
}

/// Start the watchdog thread (the browser process only).
pub fn watch() {
    let _ = started();
    let var = std::env::var("ERMINE_STARTUP_TIMEOUT").ok();
    let Some(bound) = bound_from(var.as_deref()) else {
        tracing::info!(target: crate::NOTICE, "startup: watchdog off (ERMINE_STARTUP_TIMEOUT=0)");
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("startup-watchdog".into())
        .spawn(move || {
            let deadline = started() + bound;
            while Instant::now() < deadline {
                if missing(done()).is_empty() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            let missing = missing(done());
            if missing.is_empty() {
                return;
            }
            tracing::error!("{}", verdict(&missing, bound));
            FIRED.store(true, Ordering::Release);
            crate::request_quit();
            std::thread::sleep(QUIT_GRACE);
            tracing::error!(
                "startup: the quit took longer than {} s; exiting now",
                QUIT_GRACE.as_secs()
            );
            // SAFETY: _exit ends the process without running anything else.
            unsafe { libc::_exit(EXIT_STATUS) };
        });
    if let Err(e) = spawned {
        tracing::warn!("startup: no watchdog thread ({e})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing() {
        assert_eq!(
            missing(0),
            vec![Stage::CefReady, Stage::Browser, Stage::Frame]
        );
        assert_eq!(
            missing(Stage::CefReady.bit()),
            vec![Stage::Browser, Stage::Frame]
        );
        assert_eq!(
            missing(Stage::CefReady.bit() | Stage::Frame.bit()),
            vec![Stage::Browser]
        );
        assert!(missing(7).is_empty());
    }

    #[test]
    fn a_hidden_start_waits_for_chromium_only() {
        waive(&[Stage::Browser, Stage::Frame]);
        let waived = WAIVED.load(Ordering::Acquire);
        assert_eq!(missing(waived), vec![Stage::CefReady]);
        assert!(missing(waived | Stage::CefReady.bit()).is_empty());
    }

    #[test]
    fn the_bound() {
        assert_eq!(bound_from(None), Some(BOUND));
        assert_eq!(bound_from(Some("")), Some(BOUND));
        assert_eq!(bound_from(Some("0")), None);
        assert_eq!(bound_from(Some(" 12 ")), Some(Duration::from_secs(12)));
        assert_eq!(bound_from(Some("soon")), Some(BOUND));
        // Above the store's 30 s wait on the main thread, which a start may spend.
        assert!(BOUND > Duration::from_secs(30));
    }

    #[test]
    fn the_verdict_names_what_is_missing() {
        let v = verdict(&[Stage::Browser], BOUND);
        assert!(v.contains("not done after 40 s"), "{v}");
        assert!(v.contains("the first page was created"), "{v}");
        assert!(!v.contains("Chromium started"), "{v}");
    }
}
