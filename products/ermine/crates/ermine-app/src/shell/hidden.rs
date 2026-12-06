//! `ermine --hidden` on the shell's side (the rules are `ermine_core::hidden`).
//!
//! A hidden start has its window (`resumed` creates it unshown), Chromium and the RPC
//! socket, but no tab: `open_initial_tab` waits. RPC that needs no UI is served as usual,
//! `search.results` with its page in that unshown window. A request for UI promotes it
//! first (`rpc_request` -> [`Shell::rpc_hidden_gate`] -> [`Shell::promote`]): the window
//! is shown (macOS: a regular app now, activated; X11: mapped, the fullscreen check of a
//! window that appears), and `open_initial_tab` runs the start a normal launch runs
//! (`_autosave` restored, else the start page; the config warnings, the startup scripts and
//! ermine-extras, the retention clock), with what the request opens after it as in a
//! running Ermine. Never promoted, it quits after `ermine_core::hidden::IDLE` without a
//! request (`hidden_tick`), through the same `quit` as `:quit`, which saves no session for
//! it (no tab was ever opened).
//!
//! Requests that need Chromium and come before it is ready wait for it ([`Parked`]) instead
//! of being refused: a client that started Ermine asks as soon as the socket answers.

use super::*;
use crate::rpc::Responder;
use ermine_core::hidden::{self as core, Why};
use ermine_rpc::Request;

/// What the first tabs open (`open_initial_tab`).
pub struct Launch {
    pub urls: Vec<String>,
    pub commands: Vec<String>,
    /// A promoted hidden start: `_autosave` is restored whatever `urls` says.
    pub promoted: bool,
    /// The request that promoted it opens its own page: no start page.
    pub no_start_page: bool,
}

impl Launch {
    /// The command line: `ermine [URL...] [:command...]` (flags left out).
    pub fn from_args() -> Self {
        let (commands, urls) = std::env::args()
            .skip(1)
            .filter(|a| !a.starts_with('-'))
            .partition(|a| a.starts_with(':'));
        Self {
            urls,
            commands,
            promoted: false,
            no_start_page: false,
        }
    }
}

/// An RPC request waiting for Chromium.
pub struct Parked {
    conn: u64,
    req: Request,
    responder: Option<Responder>,
}

impl Shell {
    /// Show a hidden start and run the start it skipped, once (`why` for the log;
    /// `opens_page`: the request opens a page of its own, so no start page). Nothing for
    /// an instance that is not hidden. True when it was shown now.
    pub(super) fn promote(&mut self, why: Why, opens_page: bool) -> bool {
        if !self.hidden.promote() {
            return false;
        }
        tracing::info!(
            target: crate::NOTICE,
            why = why.name(),
            elapsed_ms = self.started.elapsed().as_millis() as u64,
            "hidden: shown"
        );
        #[cfg(target_os = "macos")]
        crate::mac::become_regular();
        if let Some(w) = self.window.clone() {
            w.set_visible(true);
            if self.core.config.get_bool("window.fullscreen") {
                w.set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
            #[cfg(target_os = "linux")]
            self.note_appeared(&w);
            if !crate::test_background() {
                w.focus_window();
            }
        }
        self.launch = Some(Launch {
            urls: Vec::new(),
            commands: Vec::new(),
            promoted: true,
            no_start_page: opens_page,
        });
        // Chromium not ready yet: `CefReady` opens them.
        self.open_initial_tab();
        self.relayout();
        self.sync_chrome();
        self.request_redraw();
        true
    }

    /// Before an RPC request is dispatched: the idle clock starts again, a request that
    /// needs Chromium waits for it, and one that asks for UI shows a hidden start. The
    /// request comes back when it is to be dispatched now.
    pub(super) fn rpc_hidden_gate(
        &mut self,
        conn: u64,
        req: Request,
        responder: Option<Responder>,
    ) -> Option<(Request, Option<Responder>)> {
        self.hidden.activity(Instant::now());
        if !self.cef_ready && !self.quitting && core::waits_for_ready(&req.method) {
            tracing::debug!(conn, method = req.method, "rpc: waits for Chromium");
            self.rpc_parked.push(Parked {
                conn,
                req,
                responder,
            });
            return None;
        }
        if self.hidden.is_hidden()
            && let Some(why) = core::promotes(&req.method)
        {
            let p = req.params();
            let quits = req.method == "command.run"
                && p.get("command")
                    .and_then(|c| c.as_str())
                    .is_some_and(|c| self.command_quits(c));
            if quits {
                // `ermine-cli :quit`: a hidden start has no tab for the command line to
                // run in; it quits as RPC `quit` does.
                tracing::info!(target: crate::NOTICE, "hidden: asked to quit");
                if let Some(r) = responder {
                    r.ok(serde_json::json!({"messages": []}));
                }
                self.quit();
                return None;
            } else {
                let listed = |k: &str| {
                    p.get(k)
                        .and_then(|u| u.as_array())
                        .is_some_and(|u| !u.is_empty())
                };
                let opens_page = match req.method.as_str() {
                    "tab.open" | "pane.open" => true,
                    "instance.open" => listed("urls"),
                    _ => false,
                };
                // A bare second `ermine` (`instance.open` with nothing to open) is the
                // start itself: no start page on top of the session it restored.
                let bare = req.method == "instance.open" && !listed("urls") && !listed("commands");
                if self.promote(why, opens_page) && bare {
                    if let Some(r) = responder {
                        r.ok(serde_json::json!({"messages": []}));
                    }
                    return None;
                }
            }
        }
        Some((req, responder))
    }

    /// Whether a command line's first command is `quit` (an alias such as `qa` or `wq`
    /// resolved first).
    fn command_quits(&self, line: &str) -> bool {
        let first = line
            .trim()
            .trim_start_matches(':')
            .split([' ', ';'])
            .next()
            .unwrap_or("");
        let name = self
            .core
            .parser_config
            .aliases
            .get(first)
            .and_then(|a| a.split_whitespace().next().map(str::to_string))
            .unwrap_or_else(|| first.to_string());
        core::quits(&name)
    }

    /// Chromium is ready: the requests that waited for it, in order.
    pub(super) fn rpc_release_parked(&mut self) {
        for p in std::mem::take(&mut self.rpc_parked) {
            self.rpc_request(p.conn, p.req, p.responder);
        }
    }

    /// macOS: Ermine opened again (`rapp`; only a hidden start takes it): shown, or the
    /// window raised once it has been.
    pub(super) fn reopened(&mut self) {
        if self.hidden.is_hidden() {
            self.promote(Why::Reopen, false);
        } else if let Some(w) = self.window.clone() {
            w.focus_window();
        }
    }

    /// Something is going on that a hidden start must not quit under: a hidden page, or a
    /// request waiting for Chromium.
    fn hidden_busy(&self) -> bool {
        !self.serps.is_empty() || !self.rpc_parked.is_empty()
    }

    /// When a hidden start quits for idleness (None: never).
    pub(super) fn hidden_deadline(&self) -> Option<Instant> {
        if self.quitting {
            return None;
        }
        self.hidden.deadline(self.hidden_busy())
    }

    /// A hidden start idle for long enough quits, as `:quit` does.
    pub(super) fn hidden_tick(&mut self, now: Instant) {
        if self.quitting || !self.hidden.idle_due(now, self.hidden_busy()) {
            return;
        }
        tracing::info!(
            target: crate::NOTICE,
            uptime_s = self.started.elapsed().as_secs(),
            "hidden: no request for a while and never shown; quitting"
        );
        self.quit();
    }

    /// `version`'s `hidden`.
    pub(super) fn is_hidden(&self) -> bool {
        self.hidden.is_hidden()
    }
}
