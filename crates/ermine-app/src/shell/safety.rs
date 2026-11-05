//! Phishing and malware warnings in the shell (`content.safety.*`): the warning page
//! (`ermine://warning`) and its three actions, `ermine://security`, the page scripts' reports
//! (a fake sign-in, a clipboard write) and the block list downloads. The navigation checks
//! run in `on_before_browse` against `crate::safety`; the decisions are
//! `ermine_core::safety`.
//!
//! A warning replaces the page in its tab: a navigation is cancelled before it starts and
//! the tab loads `ermine://warning?id=N` instead; a page the scripts reported (already
//! loaded) is followed by the warning page, so "Go back" goes two steps back. The actions
//! are `ermine://warning/do?token=..&id=N&cmd=back|continue|allow` links, run only from an
//! `ermine://` page carrying this run's token (`urlmarks::action_permitted`), as the
//! bookmarks, tabs and themes pages' actions are.

use super::pages::{esc, page, time_str};
use super::*;
use crate::safety::{Found, Verdict};
use crate::scheme::Page;
use ermine_core::safety::{Kind, clickfix, signin};
use std::sync::{Arc, Mutex};

pub(super) const SIGNIN_JS: &str = include_str!("../js/signin.js");
pub(super) const CLIP_JS: &str = include_str!("../js/clip.js");

/// Lists older than this are downloaded again after the first page of a start loads.
const STALE: u64 = 24 * 3600;
/// Warnings kept for `ermine://security`.
const KEEP_WARNINGS: usize = 200;

/// One warning shown this run.
pub(super) struct Warning {
    id: u64,
    at: i64,
    browser: i32,
    /// The tab's title when it was shown.
    tab: String,
    /// The page the warning stands in for ("Continue once" loads it).
    url: String,
    /// The host the check was about (allowed or exempted by the actions).
    host: String,
    kind: Kind,
    /// What was found, one sentence.
    what: String,
    /// Details for the page: (label, text).
    rows: Vec<(&'static str, String)>,
    /// What the user did.
    choice: Option<&'static str>,
    /// Steps "Go back" takes; 0 closes the tab (nothing to go back to).
    back: u8,
}

#[derive(Default)]
pub(super) struct Safety {
    warnings: Vec<Warning>,
    next_id: u64,
    /// Clipboard writes refused for want of user activation.
    refused: usize,
    /// Configured list sources, as last applied (None before the first config).
    sources: Option<Vec<String>>,
    /// A download of the lists is in flight.
    updating: bool,
    /// The cache was read at startup and is missing, stale or for other lists.
    stale: bool,
    /// The first page of this run has loaded.
    first_load: bool,
    /// The page scripts installed: (sign-in check, clipboard guard).
    pub(super) scripts: (bool, bool),
    /// A command to take off the clipboard once it lands there (the page's write may
    /// reach the clipboard after its report): the text, until when to look, next look.
    revoke: Option<(String, Instant, Instant)>,
    /// The last command a page copied: (browser, hash of the text, when). A copy can be
    /// reported twice (`execCommand` and the `copy` event's `setData`): one warning.
    last_clip: Option<(i32, u64, Instant)>,
}

/// How long and how often to look for a reported command on the clipboard.
const REVOKE_FOR: Duration = Duration::from_secs(2);
const REVOKE_EVERY: Duration = Duration::from_millis(50);

/// Take `text` off the clipboard if it is there (and nothing the user copied since).
#[cfg(not(target_os = "linux"))]
fn revoke(text: &str) -> bool {
    match clipboard_get() {
        Ok(cur) if cur.trim() == text.trim() || (text.len() >= 8000 && cur.starts_with(text)) => {
            clipboard_set("").is_ok()
        }
        _ => false,
    }
}

/// X11: reading the clipboard while Chromium owns it waits for Chromium to answer, which it
/// cannot while the main thread waits (arboard times out). The clipboard is cleared instead,
/// now and once more `X11_AGAIN` later, after the page's write has surely landed.
#[cfg(target_os = "linux")]
fn revoke(_text: &str) -> bool {
    clipboard_set("").is_ok()
}

#[cfg(target_os = "linux")]
const X11_AGAIN: Duration = Duration::from_millis(300);

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn host_of(url: &str) -> Option<String> {
    ermine_core::retention::host_of(url)
}

/// Whether one of `b`'s frames shows a document of `host`.
fn frame_shows(b: &Browser, host: &str) -> bool {
    let mut ids = cef::CefStringList::new();
    b.frame_identifiers(Some(&mut ids));
    ids.into_iter().any(|id| {
        b.frame_by_identifier(Some(&CefString::from(id.as_str())))
            .is_some_and(|f| {
                host_of(&CefString::from(&f.url()).to_string()).as_deref() == Some(host)
            })
    })
}

/// The warning's row naming the page when the report came from a frame of another host.
fn framed_in(page_url: &str, host: &str) -> Option<(&'static str, String)> {
    let page = host_of(page_url)?;
    (page != host).then_some(("In a frame of", page))
}

/// Whether a switch is on anywhere (globally or for some pattern): its page script is then
/// installed.
fn wanted(cfg: &Config, name: &str) -> bool {
    cfg.get_bool(name)
        || cfg
            .pattern_values(name)
            .iter()
            .any(|(_, v)| v.as_bool() == Some(true))
}

fn short(text: &str, max: usize) -> String {
    let t: String = text.chars().take(max).collect();
    if t.len() < text.len() {
        format!("{t}…")
    } else {
        t
    }
}

impl Shell {
    /// The page scripts `content.safety.signin` and `content.safety.clipboard` want.
    pub(super) fn safety_scripts_wanted(&self) -> (bool, bool) {
        let cfg = &self.core.config;
        (
            wanted(cfg, "content.safety.signin"),
            wanted(cfg, "content.safety.clipboard"),
        )
    }

    /// A navigation check found something (`on_before_browse` cancelled the navigation).
    pub(super) fn safety_navigation(
        &mut self,
        browser: i32,
        url: String,
        host: String,
        found: Found,
    ) {
        let (kind, what, rows) = match found {
            Found::List { list } => (
                Kind::List,
                format!("{host} is on the block list “{list}”."),
                vec![("Listed on", list)],
            ),
            Found::Lookalike {
                domain,
                target,
                why,
            } => {
                let what = match &target {
                    Some(t) => format!("{domain} looks like {t}: {}.", why.describe()),
                    None => format!("{domain}: {}.", why.describe()),
                };
                let mut rows = vec![("Domain", domain)];
                if let Some(t) = target {
                    rows.push(("Looks like", t));
                }
                (Kind::Lookalike, what, rows)
            }
        };
        self.safety_warn(browser, url, host, kind, what, rows, false);
    }

    /// Replace the page in `browser` by the warning page.
    #[allow(clippy::too_many_arguments)]
    fn safety_warn(
        &mut self,
        browser: i32,
        url: String,
        host: String,
        kind: Kind,
        what: String,
        rows: Vec<(&'static str, String)>,
        in_page: bool,
    ) {
        self.with_browser_window(Some(browser), |s| {
            let Some((t, p)) = s.locate(browser) else {
                return;
            };
            let pane = &s.tabs[t].panes()[p];
            let Some(b) = pane.browser.clone() else {
                return;
            };
            let tab = pane.title.clone();
            let back = if in_page {
                if b.can_go_back() != 0 { 2 } else { 0 }
            } else {
                let committed = b
                    .main_frame()
                    .map(|f| CefString::from(&f.url()).to_string())
                    .unwrap_or_default();
                if committed.is_empty() || committed == "about:blank" {
                    0
                } else {
                    1
                }
            };
            s.safety.next_id += 1;
            let id = s.safety.next_id;
            tracing::warn!(id, kind = kind.name(), url, "safety warning: {what}");
            let target = format!(
                "ermine://warning?id={id}&kind={}&url={}",
                kind.name(),
                urlmarks::percent_encode(&url)
            );
            if let Some(f) = b.main_frame() {
                f.load_url(Some(&CefString::from(target.as_str())));
            }
            if let Some((tab_id, pane_id)) = s.rpc_ids_of(browser) {
                s.rpc_emit(
                    "security.warning",
                    serde_json::json!({
                        "id": id, "tab": tab_id, "pane": pane_id, "url": url,
                        "host": host, "kind": kind.name(), "reason": what,
                    }),
                );
            }
            s.safety.warnings.push(Warning {
                id,
                at: crate::history::now(),
                browser,
                tab,
                url,
                host,
                kind,
                what,
                rows,
                choice: None,
                back,
            });
            if s.safety.warnings.len() > KEEP_WARNINGS {
                s.safety.warnings.remove(0);
            }
        });
    }

    /// A signal from the safety page scripts; false for any other. The sign-in check runs
    /// in Ermine's world, the clipboard guard in the page's (`world::Source`): each one's
    /// reports count only with its own key.
    pub(super) fn safety_signal(
        &mut self,
        browser: i32,
        from: world::Source,
        signal: &str,
    ) -> bool {
        if from == world::Source::World
            && let Some(rest) = signal.strip_prefix("signin:")
        {
            let (names, href) = rest.split_once(' ').unwrap_or((rest, ""));
            self.safety_signin(browser, names, href);
            return true;
        }
        if from != world::Source::Main {
            return false;
        }
        if signal == "clip:refused" {
            self.safety.refused += 1;
            tracing::info!(
                browser,
                "safety: refused a clipboard write without user activation"
            );
            return true;
        }
        // `clip:write:HREF TEXT`: HREF is the reporting document's address (a frame's).
        for (prefix, shown) in [("clip:write:", false), ("clip:shown:", true)] {
            if let Some(rest) = signal.strip_prefix(prefix) {
                let (href, text) = rest.split_once(' ').unwrap_or(("", rest));
                self.safety_clipboard(browser, href, text, shown);
                return true;
            }
        }
        false
    }

    /// The pane's URL (the page in the tab) and the address of the document that reported
    /// from it: `href` when one of the pane's frames shows a document of its host (a frame
    /// of another site, `frames.rs`), else the pane's URL. A report's address is the page's
    /// word; CEF's frame list is not, so a page cannot name a host it does not show.
    fn safety_urls(&mut self, browser: i32, href: &str) -> Option<(String, String)> {
        self.with_browser_window(Some(browser), |s| {
            let pane = s.pane_by_id(browser)?;
            let page = pane.url.clone();
            let shown = match (host_of(href), &pane.browser) {
                (Some(h), _) if host_of(&page).as_deref() == Some(h.as_str()) => true,
                (Some(h), Some(b)) => frame_shows(b, &h),
                _ => false,
            };
            let doc = if shown {
                href.to_string()
            } else {
                page.clone()
            };
            Some((page, doc))
        })
    }

    /// The sign-in check reported Microsoft's sign-in signs in a document at `href`.
    fn safety_signin(&mut self, browser: i32, names: &str, href: &str) {
        let Some((page_url, href)) = self.safety_urls(browser, href) else {
            return;
        };
        let href = href.as_str();
        if !self
            .core
            .config
            .get_for("content.safety.signin", Some(&page_url))
            .as_bool()
            .unwrap_or(false)
        {
            return;
        }
        let Ok(doc) = url::Url::parse(href) else {
            return;
        };
        let Some(host) = doc.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        if crate::safety::allowed(&host) || crate::safety::exempted(&host, Kind::Signin) {
            return;
        }
        let signals = signin::Signals::parse(names);
        let mut hosts = crate::safety::signin_hosts();
        hosts.extend(crate::entra::authorities());
        if !signin::fake_signin(&host, doc.path(), &signals, &hosts) {
            tracing::debug!(host, names, "safety: sign-in signals on a sign-in host");
            return;
        }
        if self.safety_recent(browser, Kind::Signin) {
            return;
        }
        let what = format!(
            "{host} shows a page dressed as Microsoft's sign-in ({}), but it is not Microsoft's.",
            signals.describe()
        );
        let mut rows = vec![
            ("Host", host.clone()),
            ("Signs of Microsoft's page", signals.describe()),
        ];
        rows.extend(framed_in(&page_url, &host));
        self.safety_warn(browser, page_url, host, Kind::Signin, what, rows, true);
    }

    /// A document at `href` wrote `text` to the clipboard (with user activation).
    fn safety_clipboard(&mut self, browser: i32, href: &str, text: &str, shown: bool) {
        let Some((page_url, doc_url)) = self.safety_urls(browser, href) else {
            return;
        };
        if !self
            .core
            .config
            .get_for("content.safety.clipboard", Some(&page_url))
            .as_bool()
            .unwrap_or(false)
        {
            return;
        }
        let host = host_of(&doc_url).unwrap_or_default();
        if crate::safety::allowed(&host) || crate::safety::exempted(&host, Kind::Clipboard) {
            return;
        }
        let Some(why) = clickfix::trap_copied(text, shown) else {
            tracing::debug!(
                browser,
                chars = text.len(),
                shown,
                "safety: a page copied text"
            );
            return;
        };
        // Take it back: only what the page wrote, never what the user copied since. The
        // write may land after this report: look again for a moment.
        let revoked = revoke(text);
        if !revoked {
            let now = Instant::now();
            self.safety.revoke = Some((text.to_string(), now + REVOKE_FOR, now + REVOKE_EVERY));
        }
        #[cfg(target_os = "linux")]
        {
            let again = Instant::now() + X11_AGAIN;
            self.safety.revoke = Some((text.to_string(), again, again));
        }
        let key = (browser, ermine_core::safety::lists::hash(text.trim()));
        let now = Instant::now();
        // The same copy reported again while its warning is still unanswered.
        let unanswered = self
            .safety
            .warnings
            .iter()
            .rev()
            .find(|w| w.browser == browser && w.kind == Kind::Clipboard)
            .is_some_and(|w| w.choice.is_none());
        let repeat = unanswered
            && self
                .safety
                .last_clip
                .is_some_and(|(b, h, at)| (b, h) == key && now - at < Duration::from_secs(3));
        self.safety.last_clip = Some((key.0, key.1, now));
        tracing::info!(
            browser,
            "safety: a page copied a command ({why}); {}",
            if revoked {
                "taken off the clipboard"
            } else {
                "not on the clipboard yet"
            }
        );
        if repeat {
            return;
        }
        let what = format!(
            "The page put a command on the clipboard and wants you to run it: {why}. Ermine \
             took it off the clipboard."
        );
        let mut rows = vec![("Copied text", short(text, 600)), ("Page", host.clone())];
        rows.extend(framed_in(&page_url, &host));
        self.safety_warn(browser, page_url, host, Kind::Clipboard, what, rows, true);
    }

    /// A warning of `kind` was just shown in `browser` (two reports of one copy).
    fn safety_recent(&self, browser: i32, kind: Kind) -> bool {
        let now = crate::history::now();
        self.safety
            .warnings
            .iter()
            .rev()
            .take(5)
            .any(|w| w.browser == browser && w.kind == kind && now - w.at < 3)
    }

    pub(super) fn safety_deadline(&self) -> Option<Instant> {
        self.safety.revoke.as_ref().map(|r| r.2)
    }

    pub(super) fn safety_tick(&mut self, now: Instant) {
        let Some((text, until, next)) = self.safety.revoke.take() else {
            return;
        };
        if next > now {
            self.safety.revoke = Some((text, until, next));
        } else if revoke(&text) {
            tracing::info!("safety: took the command off the clipboard");
        } else if now < until {
            self.safety.revoke = Some((text, until, now + REVOKE_EVERY));
        } else {
            tracing::info!("safety: the command never reached the clipboard");
        }
    }

    fn safety_find(&self, query: &str) -> Option<&Warning> {
        let id: u64 = query_param(query, "id").parse().ok()?;
        self.safety.warnings.iter().find(|w| w.id == id)
    }

    /// `ermine://warning?id=N`.
    pub(super) fn page_warning(&self, query: &str) -> Page {
        let Some(w) = self.safety_find(query) else {
            let url = query_param(query, "url");
            return page(
                "Warning",
                &format!(
                    "<h1>Warning from an earlier run</h1><p>Ermine stopped this page in a \
                     run that has ended; its choices are gone. The page was:</p>\
                     <p><code>{}</code></p><p class=\"desc\">Open it again to have it checked \
                     again.</p>",
                    esc(&url)
                ),
            );
        };
        let token = &self.urlmarks.token;
        let (title, intro) = match w.kind {
            Kind::List => (
                "Dangerous site",
                "A block list of phishing and malware sites names this page. Pages on such \
                 lists imitate sign-ins and shops to take passwords and card numbers, or hand \
                 out malware.",
            ),
            Kind::Lookalike => (
                "This address imitates another site",
                "The domain looks like the name of a site you know, but it is a different \
                 site. Fraudulent sites pick such names so that the address bar looks right \
                 at a glance.",
            ),
            Kind::Signin => (
                "Fake Microsoft sign-in",
                "This page is dressed as Microsoft's sign-in, but Microsoft does not run it. \
                 What you type into it goes to whoever does. Your organisation's real \
                 sign-in is on login.microsoftonline.com or a host your organisation names.",
            ),
            Kind::Clipboard => (
                "This page wants you to run a command",
                "The page copied a command and wants you to paste it into the Run box \
                 (Win+R), a terminal or the address bar, often to \"prove you are human\". \
                 Running it would install malware. No real check ever asks you to do this.",
            ),
        };
        let link = |cmd: &str, id: &str, class: &str, text: &str| {
            format!(
                "<a id=\"{id}\" class=\"btn {class}\" href=\"ermine://warning/do?token={token}\
                 &amp;id={}&amp;cmd={cmd}\">{text}</a>",
                w.id
            )
        };
        let back_text = if w.back == 0 {
            "Close the tab"
        } else {
            "Go back"
        };
        let mut rows = format!(
            "<tr><td class=\"k\">Address</td><td class=\"m\">{}</td></tr>",
            esc(&w.url)
        );
        for (k, v) in &w.rows {
            rows.push_str(&format!(
                "<tr><td class=\"k\">{}</td><td class=\"m\">{}</td></tr>",
                esc(k),
                esc(v)
            ));
        }
        let continue_note = match w.kind {
            Kind::Clipboard => {
                "Continue once reloads the page and lets it copy commands until \
                                Ermine quits."
            }
            _ => "Continue once loads the page and lets this host through until Ermine quits.",
        };
        let body = format!(
            "{WARNING_STYLE}<div class=\"warning\"><h1>{}</h1><p class=\"what\">{}</p>\
             <p>{}</p><table>{rows}</table><div class=\"acts\">{}{}{}</div>\
             <p class=\"desc\">{continue_note} Always allow adds <code>{}</code> to \
             <code>content.safety.allow</code>. Every warning of this run is on \
             <a href=\"ermine://security\">ermine://security</a>.</p></div>",
            esc(title),
            esc(&w.what),
            esc(intro),
            link("back", "back", "primary", back_text),
            link("continue", "continue", "", "Continue once"),
            link("allow", "allow", "", "Always allow this site"),
            esc(&w.host),
        );
        page(title, &body)
    }

    /// `ermine://warning/do?token=..&id=N&cmd=back|continue|allow`.
    pub(super) fn warning_action(&mut self, query: &str, initiator: &str) -> Page {
        if !urlmarks::action_permitted(
            initiator,
            &query_param(query, "token"),
            &self.urlmarks.token,
        ) {
            tracing::warn!(initiator, "warning page action refused");
            return Page::forbidden(
                "A warning page action was refused: it did not come from an ermine:// page \
                 of this run of Ermine.",
            );
        }
        let cmd = query_param(query, "cmd");
        let Some(w) = self.safety_find(query) else {
            return Page::not_found("no such warning in this run");
        };
        let (browser, url, host, kind, back) =
            (w.browser, w.url.clone(), w.host.clone(), w.kind, w.back);
        let id = w.id;
        let choice = match cmd.as_str() {
            "back" => {
                self.with_browser_window(Some(browser), |s| {
                    if back > 0 {
                        s.eval_js_in(browser, &format!("history.go(-{back})"));
                    } else if let Some((t, p)) = s.locate(browser) {
                        s.close_pane_at(t, p, true);
                    }
                });
                if back > 0 {
                    "went back"
                } else {
                    "closed the tab"
                }
            }
            "continue" | "allow" => {
                if cmd == "allow" {
                    self.run_command_line(
                        &format!("config-list-add content.safety.allow {host}"),
                        None,
                    );
                } else {
                    crate::safety::exempt(&host, kind);
                }
                self.with_browser_window(Some(browser), |s| {
                    if let Some(f) = s
                        .pane_by_id(browser)
                        .and_then(|p| p.browser.as_ref())
                        .and_then(|b| b.main_frame())
                    {
                        f.load_url(Some(&CefString::from(url.as_str())));
                    }
                });
                if cmd == "allow" {
                    "always allowed"
                } else {
                    "continued once"
                }
            }
            _ => return Page::forbidden("not a warning page action"),
        };
        tracing::info!(
            id,
            choice,
            kind = kind.name(),
            host,
            "safety warning answered"
        );
        if let Some(w) = self.safety.warnings.iter_mut().find(|w| w.id == id) {
            w.choice = Some(choice);
        }
        Page::no_content()
    }

    /// `ermine://security`: this run's warnings and the lists' state.
    pub(super) fn page_security(&self) -> Page {
        let cfg = &self.core.config;
        let on = |name: &str| if cfg.get_bool(name) { "on" } else { "off" };
        let mut body = String::from(
            "<h1>Security</h1><p class=\"desc\">Phishing and malware warnings \
             (<code>content.safety.*</code>, <a href=\"ermine://help/config#phishing-and-malware-warnings\">\
             docs</a>). Everything is checked here, on this computer; only the block lists \
             are downloaded.</p>",
        );
        let (targets, sites, frequent) = crate::safety::lookalike_counts();
        let sources = cfg.get_str_list("content.safety.lists");
        body.push_str(&format!(
            "<h2>Checks</h2><table>\
             <tr><td class=\"k\">Block lists</td><td>{} configured</td></tr>\
             <tr><td class=\"k\">Look-alike domains</td><td>{}: {targets} names compared \
             with ({frequent} of them sites you visited {}+ times), {sites} sites in the \
             history never warned about</td></tr>\
             <tr><td class=\"k\">Fake Microsoft sign-in</td><td>{}</td></tr>\
             <tr><td class=\"k\">Clipboard guard</td><td>{}: {} writes without user \
             activation refused</td></tr></table>",
            sources.len(),
            on("content.safety.lookalike"),
            crate::safety::FREQUENT,
            on("content.safety.signin"),
            on("content.safety.clipboard"),
            self.safety.refused,
        ));
        body.push_str(&self.fingerprint_section());
        let lists = crate::safety::list_status();
        body.push_str("<h2>Block lists</h2>");
        if lists.is_empty() {
            body.push_str(&format!(
                "<p class=\"empty\">No list loaded{}. <code>:adblock-update</code> downloads \
                 them.</p>",
                if self.safety.updating {
                    " (downloading)"
                } else {
                    ""
                }
            ));
        } else {
            body.push_str(
                "<table><tr><th>List</th><th>Hosts</th><th>URLs</th><th>Published</th>\
                 <th>Downloaded</th></tr>",
            );
            for (source, title, hosts, urls, updated, fetched) in &lists {
                body.push_str(&format!(
                    "<tr><td>{}<br><span class=\"desc\">{}</span></td><td>{hosts}</td>\
                     <td>{urls}</td><td>{}</td><td>{}</td></tr>",
                    esc(title),
                    esc(source),
                    esc(updated),
                    time_str(*fetched as i64)
                ));
            }
            body.push_str(&format!(
                "</table><p class=\"desc\">{} KiB in memory, 8 bytes an entry.</p>",
                crate::safety::list_bytes() / 1024
            ));
        }
        body.push_str("<h2>Warnings this run</h2>");
        if self.safety.warnings.is_empty() {
            body.push_str("<p class=\"empty\">None.</p>");
        } else {
            body.push_str(
                "<table><tr><th>Time</th><th>Tab</th><th>Address</th><th>Why</th>\
                 <th>Choice</th></tr>",
            );
            for w in self.safety.warnings.iter().rev() {
                body.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td><td class=\"m\">{}</td><td>{}</td><td>{}</td></tr>",
                    time_str(w.at),
                    esc(&w.tab),
                    esc(&w.url),
                    esc(&w.what),
                    w.choice.unwrap_or("none yet")
                ));
            }
            body.push_str("</table>");
        }
        page("Security", &body)
    }

    // --- the lists ------------------------------------------------------------------------

    /// The cache was read at startup: its sources and oldest download, None without one.
    pub(super) fn safety_loaded(&mut self, cache: Option<(Vec<String>, u64)>) {
        let configured = self.core.config.get_str_list("content.safety.lists");
        self.safety.stale = !configured.is_empty()
            && match &cache {
                None => true,
                Some((sources, oldest)) => {
                    *sources != configured || unix_now().saturating_sub(*oldest) > STALE
                }
            };
        if let Some((sources, _)) = &cache
            && *sources != configured
        {
            crate::safety::retain_sources(&configured);
        }
        if self.safety.stale && self.safety.first_load {
            self.safety_update(true);
        }
    }

    /// A page finished loading: the first time, download stale lists.
    pub(super) fn safety_page_loaded(&mut self) {
        if std::mem::replace(&mut self.safety.first_load, true) {
            return;
        }
        if self.safety.stale {
            self.safety_update(true);
        }
    }

    /// The config changed: lists added or removed are downloaded or dropped.
    pub(super) fn safety_config_changed(&mut self) {
        let configured = self.core.config.get_str_list("content.safety.lists");
        match self.safety.sources.replace(configured.clone()) {
            Some(old) if old != configured && self.cef_ready => {
                crate::safety::retain_sources(&configured);
                if !configured.is_empty() {
                    self.safety_update(false);
                }
            }
            _ => {}
        }
    }

    /// Download `content.safety.lists` and rebuild (`:adblock-update`, a stale cache, a
    /// changed setting). `quiet` reports only failures.
    pub(super) fn safety_update(&mut self, quiet: bool) {
        let sources = self.core.config.get_str_list("content.safety.lists");
        if sources.is_empty() || self.safety.updating {
            return;
        }
        self.safety.updating = true;
        self.safety.stale = false;
        if !quiet {
            self.info(format!(
                "safety: downloading {} list{}...",
                sources.len(),
                if sources.len() == 1 { "" } else { "s" }
            ));
        }
        tracing::info!(lists = sources.len(), "safety: downloading the block lists");
        type Results = Arc<Mutex<(Vec<Option<crate::safety::Fetched>>, usize)>>;
        let results: Results = Arc::new(Mutex::new((vec![None; sources.len()], sources.len())));
        for (i, source) in sources.iter().enumerate() {
            let results = results.clone();
            let src = source.clone();
            crate::fetch::fetch(
                source,
                Box::new(move |result| {
                    let text = match result {
                        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
                        Err(e) => {
                            tracing::warn!("safety: {src}: {e}");
                            let msg = format!("safety: {src}: {e}");
                            shell_call(move |s| s.error(msg));
                            None
                        }
                    };
                    let done = {
                        let mut r = results.lock().unwrap();
                        r.0[i] = Some((src.clone(), text));
                        r.1 -= 1;
                        r.1 == 0
                    };
                    if done {
                        let fetched: Vec<crate::safety::Fetched> =
                            std::mem::take(&mut results.lock().unwrap().0)
                                .into_iter()
                                .flatten()
                                .collect();
                        shell_call(move |s| s.safety_fetched(fetched, quiet));
                    }
                }),
            );
        }
    }

    fn safety_fetched(&mut self, fetched: Vec<crate::safety::Fetched>, quiet: bool) {
        if fetched.iter().all(|(_, t)| t.is_none()) {
            self.safety.updating = false;
            return self.error("safety: no list could be downloaded".into());
        }
        crate::safety::rebuild(fetched, move |result| {
            call_on_main(move |s| {
                s.safety.updating = false;
                match result {
                    Ok((lists, hosts, urls)) => {
                        tracing::info!(
                            "safety: built {lists} block lists: {hosts} hosts, {urls} URLs"
                        );
                        if !quiet {
                            s.info(format!(
                                "safety: Read {hosts} hosts and {urls} URLs from {lists} lists."
                            ));
                        }
                    }
                    Err(e) => s.error(format!("safety: {e}")),
                }
            });
        });
    }
}

/// A query parameter, percent-decoded; empty when missing.
fn query_param(query: &str, name: &str) -> String {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
        .map(urlmarks::percent_decode)
        .unwrap_or_default()
}

/// The warning page's look, in the theme's colours where the theme gives pages colours.
const WARNING_STYLE: &str = "<style>.warning{max-width:46em;margin:3em auto}\
.warning h1{font-size:1.8em;color:#b3261e}.warning .what{font-size:1.15em;font-weight:600}\
.warning table{margin:1em 0;table-layout:auto}.warning td.k{width:12em}\
.acts{display:flex;flex-wrap:wrap;gap:.8em;margin:1.6em 0}\
.btn{display:inline-block;padding:.55em 1.2em;border-radius:.4em;border:1px solid var(--border,#bbb);\
color:var(--fg,#222);background:var(--panel,#fff);font-weight:600}\
.btn:hover{text-decoration:none;border-color:var(--accent,#1a0dab)}\
.btn.primary{background:var(--accent,#1a0dab);border-color:var(--accent,#1a0dab);color:var(--bg,#fff)}\
@media (prefers-color-scheme: dark){.warning h1{color:#f2b8b5}.btn{color:var(--fg,#ddd);\
background:var(--panel,#26262b);border-color:var(--border,#444)}\
.btn.primary{background:var(--accent,#8ab4f8);border-color:var(--accent,#8ab4f8);color:var(--bg,#1b1b1f)}}\
</style>";

/// What `on_before_browse` does with a verdict: true cancels the navigation.
pub(super) fn handle_verdict(browser: i32, url: &str, verdict: Verdict) -> bool {
    match verdict {
        Verdict::Go => false,
        Verdict::Cancel => {
            tracing::info!(
                browser,
                "safety: cancelled a frame from a listed host: {url}"
            );
            true
        }
        Verdict::Warn(host, found) => {
            let url = url.to_string();
            shell_call(move |s| s.safety_navigation(browser, url, host, found));
            true
        }
    }
}
