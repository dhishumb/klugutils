//! Tab discarding. A background pane unused for
//! `tabs.discard.after` minutes, or the least recently used one when the system is short
//! of memory, gives its browser (and with it its renderer process) back. The `Pane` stays
//! in its tab with its pane id, URL, title, name, mode and mute, so the tab bar,
//! `ermine://tabs`, sessions and RPC still list it; `relayout` gives a discarded pane
//! that comes into view a new browser on its URL (`wake_pane`). Restored sessions open
//! their background tabs this way (`open_session_tab`).
//!
//! `ermine_core::discard` decides from the facts gathered here. Two facts need the page:
//! media playing and unsaved form input, which `PROBE_JS` reads just before a discard.
//! Back/forward history does not survive: CEF cannot restore navigation entries into a
//! new browser.

use super::*;
use ermine_core::discard::{self as policy, PaneFacts, Trigger};

/// What a page method on a discarded pane answers.
pub(super) const DISCARDED: &str = "the pane is discarded";

/// How often the timer looks while some window has a live background pane.
const CHECK: Duration = Duration::from_secs(30);
/// Under memory pressure: one more pane this often until it eases.
const PRESSURE_STEP: Duration = Duration::from_secs(2);
/// A pane the probe found busy is not asked again before this.
const BUSY_AGAIN: Duration = Duration::from_secs(600);
/// A pane being probed is skipped this long (the answer normally takes milliseconds).
const PROBING: Duration = Duration::from_secs(30);

/// Whether the page would lose something a reload cannot give back: playing media
/// (not muted), or a form field whose value differs from what the page loaded with. `""`
/// when nothing. An `onbeforeunload` handler is no sign: news sites (bbc.com) set one on
/// every page, which would keep them loaded forever.
const PROBE_JS: &str = r#"(() => {
  for (const m of document.querySelectorAll("video, audio")) {
    if (!m.paused && !m.ended && !m.muted && m.volume > 0) return "media";
  }
  for (const el of document.querySelectorAll("input, textarea, select")) {
    if (el.disabled) continue;
    if (el.tagName === "SELECT") {
      const d = [...el.options].findIndex((o) => o.defaultSelected);
      if (!el.multiple && el.selectedIndex !== (d < 0 ? 0 : d)) return "form";
      continue;
    }
    const t = (el.type || "").toLowerCase();
    if (t === "checkbox" || t === "radio") {
      if (el.checked !== el.defaultChecked) return "form";
    } else if (!["hidden", "submit", "button", "reset", "image", "file"].includes(t)) {
      if (el.value !== el.defaultValue) return "form";
    }
  }
  return "";
})()"#;

/// The `Pane::id` of a pane with no browser: negative, so no CEF event finds it, and
/// unique, so `locate` still does.
pub(super) fn placeholder_id(pane_id: u64) -> i32 {
    -i32::try_from(pane_id).unwrap_or(i32::MAX)
}

impl Pane {
    /// A pane for `url` with no browser yet, under a new pane id: a restored background
    /// tab, or the base of a browser-backed pane (`wrap_pane`).
    pub(super) fn discarded(url: &str) -> Pane {
        Pane::without_browser(url, ermine_core::panes::next_pane_id())
    }

    fn without_browser(url: &str, pane_id: u64) -> Pane {
        Pane {
            browser: None,
            id: placeholder_id(pane_id),
            pane_id,
            last_used: Instant::now(),
            capturing: false,
            busy_until: None,
            title: String::new(),
            url: url.to_string(),
            url_reported: false,
            loading: false,
            muted: false,
            name: None,
            saved_mode: None,
            devtools: None,
            page_scripts: Vec::new(),
            scripts_gen: 0,
            frames: Vec::new(),
            worlds: Default::default(),
            fp_next: None,
            fp_doc: None,
            private: None,
        }
    }
}

impl Shell {
    /// The current tab's panes are in use now (called before the current tab changes).
    pub(super) fn touch_current(&mut self) {
        let now = Instant::now();
        if let Some(tab) = self.tabs.get_mut(self.current) {
            for p in tab.panes_mut() {
                p.last_used = now;
            }
        }
    }

    /// Make sure the timer runs: a tab went to the background.
    pub(super) fn arm_discard(&mut self) {
        if self.discard_at.is_none() {
            self.discard_at = Some(Instant::now() + CHECK);
        }
    }

    /// Discard pane `p` of tab `t` in the active window: close its browser, keep the
    /// pane. Refused for the current tab. Returns whether a browser closed.
    pub(super) fn discard_pane(&mut self, t: usize, p: usize) -> bool {
        if t == self.current {
            return false;
        }
        let Some(pane) = self.tabs.get_mut(t).and_then(|tab| tab.get_mut(p)) else {
            return false;
        };
        if pane.browser.is_none() {
            return false;
        }
        let mut kept = Pane::without_browser(&pane.url, pane.pane_id);
        kept.title = std::mem::take(&mut pane.title);
        kept.name = pane.name.take();
        kept.muted = pane.muted;
        kept.url_reported = pane.url_reported;
        kept.saved_mode = pane.saved_mode.take();
        kept.last_used = pane.last_used;
        let live = std::mem::replace(pane, kept);
        tracing::info!(
            pane = live.pane_id,
            browser = live.id,
            url = live.url,
            "pane discarded"
        );
        self.close_pane_browser(live);
        self.sync_chrome();
        self.request_redraw();
        true
    }

    /// Pane `p` of tab `t` is coming into view: if it is discarded, give it a browser on
    /// its URL (the page loads again).
    pub(super) fn wake_pane(&mut self, t: usize, p: usize) {
        let Some(pane) = self.tabs.get(t).and_then(|tab| tab.panes().get(p)) else {
            return;
        };
        if pane.browser.is_some() {
            return;
        }
        let url = pane.url.clone();
        let private = pane.private.clone();
        let Some(mut live) = self.create_pane(&url, false, private) else {
            return;
        };
        let Some(pane) = self.tabs[t].get_mut(p) else {
            return;
        };
        pane.browser = live.browser.take();
        pane.id = live.id;
        pane.loading = true;
        pane.last_used = Instant::now();
        pane.busy_until = None;
        if pane.muted
            && let Some(h) = pane.browser.as_ref().and_then(|b| b.host())
        {
            h.set_audio_muted(1);
        }
        let (id, pane_id) = (pane.id, pane.pane_id);
        tracing::info!(pane = pane_id, browser = id, url, "discarded pane reloaded");
        self.install_page_scripts(id);
    }

    /// Camera, microphone or screen access of browser `id` changed.
    pub(super) fn media_access_changed(&mut self, id: i32, capturing: bool) {
        self.with_browser_window(Some(id), |s| {
            if let Some(p) = s.pane_mut(id) {
                p.capturing = capturing;
            }
        });
    }

    /// The facts `ermine_core::discard` decides on, for every pane of every window.
    fn discard_facts(&self, now: Instant) -> Vec<PaneFacts> {
        let windows = std::iter::once((&self.tabs, self.current))
            .chain(self.others.iter().map(|o| (&o.tabs, o.current)));
        let mut out = Vec::new();
        for (tabs, current) in windows {
            for (ti, tab) in tabs.iter().enumerate() {
                for p in tab.panes() {
                    let host = p.browser.as_ref().and_then(|b| b.host());
                    let minutes = match self.core.config.get_for("tabs.discard.after", Some(&p.url))
                    {
                        Value::Int(m) => m.max(0) as u64,
                        _ => 0,
                    };
                    out.push(PaneFacts {
                        id: p.pane_id,
                        idle: now.saturating_duration_since(p.last_used),
                        after: Duration::from_secs(minutes * 60),
                        current: ti == current,
                        discarded: p.browser.is_none(),
                        pinned: tab.pinned(),
                        private: p.private.is_some(),
                        capturing: p.capturing,
                        devtools: host.is_some_and(|h| h.has_dev_tools() != 0),
                        downloading: self
                            .downloads
                            .iter()
                            .any(|d| d.browser == p.id && !d.finished()),
                        busy: p.busy_until.is_some_and(|t| t > now),
                    });
                }
            }
        }
        out
    }

    /// Every window's current tab is in use now.
    fn touch_all_current(&mut self) {
        self.touch_current();
        let now = Instant::now();
        for o in &mut self.others {
            if let Some(tab) = o.tabs.get_mut(o.current) {
                for p in tab.panes_mut() {
                    p.last_used = now;
                }
            }
        }
    }

    /// Choose panes for `trigger` and discard each once the page probe agrees. Returns
    /// how many were chosen, and whether any window still has a live background pane.
    fn discard_some(&mut self, trigger: Trigger) -> (usize, bool) {
        let now = Instant::now();
        self.touch_all_current();
        let facts = self.discard_facts(now);
        let more = facts.iter().any(|f| !f.current && !f.discarded);
        let chosen = policy::pick(&facts, trigger);
        for &pane_id in &chosen {
            self.probe_then_discard(pane_id);
        }
        (chosen.len(), more)
    }

    /// Ask the page whether it may go (`PROBE_JS`), then discard it unless it said no.
    fn probe_then_discard(&mut self, pane_id: u64) {
        let browser = std::iter::once(&self.tabs)
            .chain(self.others.iter().map(|o| &o.tabs))
            .flat_map(|tabs| tabs.iter().flat_map(|t| t.panes()))
            .find(|p| p.pane_id == pane_id)
            .map(|p| p.id);
        let Some(browser) = browser else {
            return;
        };
        self.with_browser_window(Some(browser), |s| {
            if let Some(p) = s
                .locate_pane(pane_id)
                .and_then(|(t, p)| s.tabs[t].get_mut(p))
            {
                p.busy_until = Some(Instant::now() + PROBING);
            }
            // The answer comes with this window swapped in again (`browser_event`).
            s.eval_js_result_in(browser, PROBE_JS, move |s, result| {
                let Some((t, p)) = s.locate_pane(pane_id) else {
                    return;
                };
                match result {
                    // No answer at all (a hung renderer, a stalled engine): the page
                    // may hold work; it is asked again later.
                    Err(e) if e.starts_with(watch::UNANSWERED) => {
                        tracing::debug!(pane = pane_id, "discard probe: {e}");
                        if let Some(pane) = s.tabs[t].get_mut(p) {
                            pane.busy_until = Some(Instant::now() + BUSY_AGAIN);
                        }
                    }
                    Ok(serde_json::Value::String(why)) if !why.is_empty() => {
                        tracing::debug!(pane = pane_id, why, "not discarding a busy pane");
                        if let Some(pane) = s.tabs[t].get_mut(p) {
                            pane.busy_until = Some(Instant::now() + BUSY_AGAIN);
                        }
                    }
                    other => {
                        // A page that cannot answer (an error page, a PDF) has nothing
                        // to lose either.
                        if let Err(e) = other {
                            tracing::debug!(pane = pane_id, "discard probe: {e}");
                        }
                        if let Some(pane) = s.tabs[t].get_mut(p) {
                            pane.busy_until = None;
                        }
                        s.discard_pane(t, p);
                    }
                }
            });
        });
    }

    /// The periodic check (`tick`): the timer, or one pane per step under pressure.
    pub(super) fn discard_tick(&mut self, now: Instant) {
        if self.discard_at.is_none_or(|t| t > now) {
            return;
        }
        self.discard_at = None;
        if self.quitting || !self.cef_ready {
            return;
        }
        #[cfg(target_os = "linux")]
        self.read_linux_pressure();
        let trigger = if self.memory_pressure {
            Trigger::Pressure
        } else {
            Trigger::Timer
        };
        let (_, more) = self.discard_some(trigger);
        if more {
            let step = if self.memory_pressure {
                PRESSURE_STEP
            } else {
                CHECK
            };
            self.discard_at = Some(now + step);
        }
    }

    /// Linux has no pressure notification to hand: `/proc/meminfo` on every check.
    #[cfg(target_os = "linux")]
    fn read_linux_pressure(&mut self) {
        let low = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| policy::low_memory(&text))
            .unwrap_or(false);
        if low != self.memory_pressure {
            tracing::info!(low, "memory pressure (MemAvailable under 10%)");
        }
        self.memory_pressure = low;
    }

    /// macOS reported a memory pressure level change (`watch_memory_pressure`).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn memory_pressure_changed(&mut self, pressure: bool) {
        tracing::info!(pressure, "memory pressure changed");
        self.memory_pressure = pressure;
        if pressure {
            self.discard_at = Some(Instant::now());
        } else {
            self.arm_discard();
        }
    }

    /// `:tab-discard [index] [--all]`.
    pub(super) fn cmd_tab_discard(&mut self, inv: &Invocation) {
        if inv.args.flag("all") {
            let (n, _) = self.discard_some(Trigger::All);
            return match n {
                0 => self.info("No background tab can be discarded".into()),
                n => self.info(format!("Discarding {n} panes")),
            };
        }
        let index = inv.args.pos(0).map(str::to_string);
        let Some(t) = self.tab_index_arg("tab-discard", index.as_deref(), inv.count) else {
            if index.is_some() || inv.count.is_some() {
                return; // tab_index_arg said why
            }
            // No index: the least recently used tab the rules allow, as under pressure.
            if self.discard_some(Trigger::Pressure).0 == 0 {
                self.info("No background tab can be discarded".into());
            }
            return;
        };
        if t == self.current {
            return self.error("tab-discard: the current tab is never discarded".into());
        }
        let n = (0..self.tabs[t].len())
            .filter(|&p| self.discard_pane(t, p))
            .count();
        if n == 0 {
            self.info(format!("Tab {} is discarded already", t + 1));
        }
    }
}

/// Watch the system's memory pressure. macOS: a GCD memory-pressure source, whose
/// handler (on a global queue) hands the level to the main thread; warn and critical
/// start discarding, normal stops it. Elsewhere `discard_tick` reads it.
pub(super) fn watch_memory_pressure() {
    #[cfg(target_os = "macos")]
    mac::watch();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::sync::Once;

    #[repr(C)]
    struct SourceType {
        _private: [u8; 0],
    }

    // libdispatch, part of libSystem.
    unsafe extern "C" {
        static _dispatch_source_type_memorypressure: SourceType;
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
        fn dispatch_source_create(
            ty: *const SourceType,
            handle: usize,
            mask: usize,
            queue: *mut c_void,
        ) -> *mut c_void;
        fn dispatch_set_context(object: *mut c_void, context: *mut c_void);
        fn dispatch_source_set_event_handler_f(
            source: *mut c_void,
            handler: extern "C" fn(*mut c_void),
        );
        fn dispatch_source_get_data(source: *mut c_void) -> usize;
        fn dispatch_resume(object: *mut c_void);
    }

    const NORMAL: usize = 0x1;
    const WARN: usize = 0x2;
    const CRITICAL: usize = 0x4;

    /// The handler's context is the source itself, which lives as long as the process.
    extern "C" fn fired(source: *mut c_void) {
        let level = unsafe { dispatch_source_get_data(source) };
        let pressure = level & (WARN | CRITICAL) != 0;
        super::call_on_main(move |s| s.memory_pressure_changed(pressure));
    }

    pub fn watch() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            let queue = dispatch_get_global_queue(0, 0);
            let source = dispatch_source_create(
                &_dispatch_source_type_memorypressure,
                0,
                NORMAL | WARN | CRITICAL,
                queue,
            );
            if source.is_null() {
                tracing::warn!("no memory pressure source");
                return;
            }
            dispatch_set_context(source, source);
            dispatch_source_set_event_handler_f(source, fired);
            dispatch_resume(source);
        });
    }
}
