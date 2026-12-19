//! Data retention: `content.retention.forget_after` minutes after a site's last page closed,
//! Ermine forgets its cookies, its site storage and its history rows, unless
//! `content.retention.keep` lists it. `ermine_core::retention` decides (the clock, the keep
//! list, the cookie verdicts); this file gathers the facts and does the I/O:
//!
//! - the open sites come from every pane of every non-private tab (and the windows still
//!   to be created), re-read whenever a pane's URL changes or a pane goes (`retention_sync`);
//! - one timer, at the earliest expiry of a site's clock or of a cookie's last access
//!   (`retention_schedule`), drives the wipes; nothing polls;
//! - a wipe (`retention_wipe`) deletes the history rows on the history worker, visits the
//!   cookie store (`crate::cookies::sweep`) and clears each origin's storage with DevTools
//!   `Storage.clearDataForOrigin` through a live non-private pane; when all of them have
//!   answered it logs one line per site and keeps it for `ermine://retention`.
//! - `clearDataForOrigin` clears only the origin's first-party storage. What a frame of
//!   another site stored under the page's site is partitioned by that site (Chromium's
//!   storage key `https://frame.example/^0https://page.example`), and reached only with
//!   `Storage.clearDataForStorageKey`. So while retention is on, frame navigations are
//!   recorded as (page site, frame origin) pairs (`retention_frame`, in memory for this
//!   run), and a wipe clears the pairs whose page or frame belongs to a forgotten site.
//!
//! Private windows have their own in-memory request context and record no history, so
//! nothing here looks at them or reaches into them.

use super::*;
use crate::cookies::site_of;
use ermine_core::retention::{Clock, Keep, Sweep, host_of, normalize_domain, origin_of};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Retention is on: the load handler reports frame loads (`retention_frame`).
pub(super) static RECORD_FRAMES: AtomicBool = AtomicBool::new(false);

/// At most this many frame origins are remembered per page site.
const FRAMES_PER_SITE: usize = 64;

/// How many forgotten sites `ermine://retention` lists.
const KEPT_RECORDS: usize = 100;

/// DevTools storage types cleared per origin: everything but cookies, which the cookie
/// sweep decides one by one (Chromium's cookie filter for an origin would take a kept
/// subdomain's cookies too).
const STORAGE_TYPES: &str = "file_systems,indexeddb,local_storage,shader_cache,websql,\
service_workers,cache_storage,interest_groups,shared_storage,storage_buckets";

#[derive(Default)]
pub(super) struct Retention {
    clock: Clock,
    /// The startup sweep ran: the clock knows the history's sites.
    started: bool,
    /// `(forget_after in ms, keep)` the clock runs with, to notice changes.
    applied: Option<(i64, Keep)>,
    /// The next wipe.
    at: Option<Instant>,
    /// When the next cookie left by the last sweep expires (Unix ms).
    cookie_next: Option<i64>,
    /// Origins the panes and same-site frames of each site showed this run (storage is
    /// cleared per origin).
    origins: BTreeMap<String, BTreeSet<String>>,
    /// Cross-site frames this run: the page's site as a storage key's top-level site
    /// (`https://example.com`) to the frame origins under it.
    frames: BTreeMap<String, BTreeSet<String>>,
    /// Wipes waiting for their answers.
    wipes: HashMap<u64, Wipe>,
    next_wipe: u64,
    /// What was forgotten, oldest first.
    forgotten: VecDeque<Forgotten>,
}

/// Why a wipe ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Timer,
    Startup,
    Config,
    Command,
}

impl Why {
    fn text(self) -> &'static str {
        match self {
            Why::Timer => "timer",
            Why::Startup => "startup",
            Why::Config => "setting changed",
            Why::Command => "retention-forget",
        }
    }
}

/// Which sites a wipe takes.
enum Scope {
    /// Those whose clock ran out (and cookies by age).
    Due,
    /// One site, now (`:retention-forget DOMAIN`).
    Site(String),
    /// Every site not kept and not open (`:retention-forget`).
    AllClosed,
}

#[derive(Clone, Debug, Default)]
struct Tally {
    cookies: usize,
    /// Origins whose storage was cleared, and those DevTools refused.
    storage: usize,
    storage_failed: usize,
    history: usize,
}

struct Wipe {
    why: Why,
    sites: BTreeMap<String, Tally>,
    /// Answers still to come (cookie sweep, history worker, one per origin).
    waiting: usize,
}

struct Forgotten {
    when: i64,
    site: String,
    tally: Tally,
    why: Why,
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `ERMINE_TEST_RETENTION_SECONDS`: `forget_after` counts seconds (tests).
fn unit_ms() -> i64 {
    static SECONDS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *SECONDS.get_or_init(|| std::env::var_os("ERMINE_TEST_RETENTION_SECONDS").is_some()) {
        1000
    } else {
        60_000
    }
}

/// `5 min`, `40 s`, `2 h 5 min`.
fn span(ms: i64) -> String {
    let s = (ms.max(0) + 999) / 1000;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", (s + 59) / 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

impl Tally {
    fn line(&self) -> String {
        let mut parts = Vec::new();
        if self.cookies > 0 {
            parts.push(format!("cookies {}", self.cookies));
        }
        if self.storage > 0 {
            parts.push("storage".to_string());
        }
        if self.storage_failed > 0 {
            parts.push(format!(
                "storage failed for {} origins",
                self.storage_failed
            ));
        }
        if self.history > 0 {
            parts.push(format!("history {}", self.history));
        }
        if parts.is_empty() {
            "nothing stored".into()
        } else {
            parts.join(", ")
        }
    }
}

impl Shell {
    /// `content.retention.forget_after` in milliseconds; 0 when off.
    fn retention_after(&self) -> i64 {
        self.core
            .config
            .get_int("content.retention.forget_after")
            .max(0)
            .saturating_mul(unit_ms())
    }

    fn retention_keep(&self) -> Keep {
        Keep::new(&self.core.config.get_str_list("content.retention.keep"))
    }

    /// The URLs shown in tabs that are not private, including windows still to be created.
    fn retention_open_urls(&self) -> Vec<&str> {
        let mut urls = Vec::new();
        let windows = std::iter::once(&self.tabs).chain(self.others.iter().map(|o| &o.tabs));
        for tabs in windows {
            urls.extend(
                tabs.iter()
                    .flat_map(|t| t.panes())
                    .filter(|p| p.private.is_none())
                    .map(|p| p.url.as_str()),
            );
        }
        for w in self.pending_windows.iter().filter(|w| !w.is_private()) {
            for t in &w.tabs {
                urls.push(t.url.as_str());
                urls.extend(t.panes.iter().map(|p| p.url.as_str()));
            }
        }
        urls
    }

    /// The sites shown now; their origins are remembered for a later storage wipe.
    fn retention_open_sites(&mut self) -> BTreeSet<String> {
        let mut seen: Vec<(String, Option<String>)> = Vec::new();
        for url in self.retention_open_urls() {
            if let Some(host) = host_of(url) {
                seen.push((site_of(&host), origin_of(url)));
            }
        }
        let mut open = BTreeSet::new();
        for (site, origin) in seen {
            if let Some(o) = origin {
                self.retention
                    .origins
                    .entry(site.clone())
                    .or_default()
                    .insert(o);
            }
            open.insert(site);
        }
        open
    }

    /// The panes changed (a URL, a pane gone, a tab added): re-read the open sites, start
    /// or stop clocks, and move the timer.
    pub(super) fn retention_sync(&mut self) {
        if self.quitting || !self.retention.started || self.retention_after() == 0 {
            return;
        }
        let open = self.retention_open_sites();
        self.retention.clock.set_open(now_ms(), open);
        self.retention_schedule();
    }

    /// Set the timer to the earliest expiry: a site's clock or a cookie's last access.
    fn retention_schedule(&mut self) {
        let after = self.retention_after();
        let next = if after == 0 {
            None
        } else {
            let keep = self.retention_keep();
            [
                self.retention.clock.next_expiry(after, &keep),
                self.retention.cookie_next,
            ]
            .into_iter()
            .flatten()
            .min()
        };
        let now = now_ms();
        self.retention.at =
            next.map(|t| Instant::now() + Duration::from_millis((t - now).max(0) as u64));
    }

    pub(super) fn retention_deadline(&self) -> Option<Instant> {
        self.retention.at
    }

    pub(super) fn retention_tick(&mut self, now: Instant) {
        // Not while quitting: the panes are closing, and the startup sweep catches up.
        if !self.quitting && self.retention.at.is_some_and(|t| t <= now) {
            self.retention.at = None;
            self.retention_wipe(Scope::Due, Why::Timer);
        }
    }

    /// The startup sweep, once CEF runs, the history is loaded and the first tab (with the
    /// restored session) exists: the history's sites start their clocks at their last
    /// visit, so those older than `forget_after` go now, and cookies go by last access.
    pub(super) fn retention_start(&mut self) {
        if self.retention.started
            || self.quitting
            || !self.cef_ready
            || !self.history.loaded
            || self.tabs.is_empty()
        {
            return;
        }
        let after = self.retention_after();
        if after == 0 {
            return;
        }
        let keep = self.retention_keep();
        self.retention.started = true;
        self.retention.applied = Some((after, keep.clone()));
        RECORD_FRAMES.store(true, Ordering::Relaxed);
        let open = self.retention_open_sites();
        self.retention.clock.set_open(now_ms(), open);
        if self.history.has_older() {
            // The in-memory copy holds only the recent URLs (`history.rs`): the sites come
            // from the database, on the history worker.
            self.history.sites(move |urls| {
                call_on_main(move |s| {
                    if s.retention.started && s.retention.applied == Some((after, keep.clone())) {
                        s.retention_seed(
                            urls.iter().map(|(u, at)| (u.as_str(), *at)),
                            after,
                            &keep,
                        );
                    }
                });
            });
            return;
        }
        let urls: Vec<(String, i64)> = self
            .history
            .entries()
            .map(|e| (e.url.clone(), e.atime))
            .collect();
        self.retention_seed(urls.iter().map(|(u, at)| (u.as_str(), *at)), after, &keep);
    }

    /// The startup sweep's second half: each history site's clock starts at its last visit
    /// (`urls`: URL and last visit in Unix seconds), then the due sites go.
    fn retention_seed<'a>(
        &mut self,
        urls: impl Iterator<Item = (&'a str, i64)>,
        after: i64,
        keep: &Keep,
    ) {
        let mut seen: HashMap<String, i64> = HashMap::new();
        for (url, atime) in urls {
            if let Some(host) = host_of(url)
                && !keep.keeps(&host)
            {
                let at = seen.entry(site_of(&host)).or_insert(i64::MIN);
                *at = (*at).max(atime.saturating_mul(1000));
            }
        }
        for (site, at) in &seen {
            self.retention.clock.seen(site, *at);
        }
        tracing::info!(
            history_sites = seen.len(),
            pending = self.retention.clock.pending(after, keep).len(),
            "retention: on, forgetting sites {} after their last page closed",
            span(after)
        );
        self.retention_wipe(Scope::Due, Why::Startup);
    }

    /// `:set` or a config reload may have changed the retention settings.
    pub(super) fn retention_config_changed(&mut self) {
        let after = self.retention_after();
        let keep = self.retention_keep();
        if self.retention.applied.as_ref() == Some(&(after, keep.clone())) {
            return;
        }
        if after == 0 {
            if self.retention.started {
                tracing::info!("retention: off");
            }
            let r = &mut self.retention;
            r.clock.clear();
            r.started = false;
            r.applied = None;
            r.at = None;
            r.cookie_next = None;
            r.origins.clear();
            r.frames.clear();
            RECORD_FRAMES.store(false, Ordering::Relaxed);
            return;
        }
        if !self.retention.started {
            return self.retention_start();
        }
        self.retention.applied = Some((after, keep));
        self.retention_wipe(Scope::Due, Why::Config);
    }

    /// `:retention-forget [DOMAIN]`.
    pub(super) fn cmd_retention_forget(&mut self, domain: Option<&str>) {
        if !self.cef_ready {
            return self.error("retention-forget: the browser is not ready yet".into());
        }
        let scope = match domain {
            None => Scope::AllClosed,
            Some(d) => {
                let Some(host) = normalize_domain(d) else {
                    return self.error(format!("retention-forget: not a domain: {d}"));
                };
                if self.retention_keep().keeps(&host) {
                    return self.error(format!(
                        "retention-forget: {host} is kept (content.retention.keep)"
                    ));
                }
                Scope::Site(site_of(&host))
            }
        };
        self.retention_wipe(scope, Why::Command);
    }

    /// Forget the sites `scope` takes: history rows now (in memory) and on the worker, the
    /// cookie sweep, each origin's storage. Finishes in `retention_answer`.
    fn retention_wipe(&mut self, scope: Scope, why: Why) {
        let now = now_ms();
        let after = self.retention_after();
        let keep = self.retention_keep();
        let open = self.retention_open_sites();
        if after > 0 {
            self.retention.clock.set_open(now, open.clone());
        }
        let mut forced = BTreeSet::new();
        let all_closed = matches!(scope, Scope::AllClosed);
        let sites: BTreeSet<String> = match scope {
            Scope::Due => self
                .retention
                .clock
                .due(now, after, &keep)
                .into_iter()
                .collect(),
            Scope::Site(site) => {
                forced.insert(site.clone());
                BTreeSet::from([site])
            }
            Scope::AllClosed => {
                let mut sites: BTreeSet<String> = self
                    .retention
                    .clock
                    .closed()
                    .map(|(s, _)| s.to_string())
                    .collect();
                sites.extend(
                    self.history
                        .entries()
                        .filter_map(|e| host_of(&e.url))
                        .filter(|h| !keep.keeps(h))
                        .map(|h| site_of(&h)),
                );
                sites.retain(|s| !open.contains(s) && !keep.keeps(s));
                sites
            }
        };
        for site in &sites {
            self.retention.clock.forget(site);
        }
        // The undo list (`u`) would bring a forgotten site's URL back: closed tabs with a
        // page of one go too, in every window.
        let forgotten = |t: &crate::session::SessionTab| {
            std::iter::once(&t.url)
                .chain(t.panes.iter().map(|p| &p.url))
                .filter_map(|u| host_of(u))
                .any(|h| !keep.keeps(&h) && sites.contains(&site_of(&h)))
        };
        self.closed_tabs.retain(|t| !forgotten(t));
        for o in &mut self.others {
            o.closed_tabs.retain(|t| !forgotten(t));
        }
        self.retention.next_wipe += 1;
        let id = self.retention.next_wipe;
        let mut wipe = Wipe {
            why,
            sites: sites
                .iter()
                .map(|s| (s.clone(), Tally::default()))
                .collect(),
            waiting: 1,
        };

        // The origins to clear, from this run's panes and the history, before the history
        // rows go; kept hosts are spared.
        let mut origins: BTreeSet<String> = BTreeSet::new();
        for site in &sites {
            origins.extend(self.retention.origins.remove(site).unwrap_or_default());
        }
        let host_matches = {
            let (keep, sites) = (keep.clone(), sites.clone());
            move |url: &str| {
                host_of(url).is_some_and(|h| !keep.keeps(&h) && sites.contains(&site_of(&h)))
            }
        };
        origins.extend(
            self.history
                .entries()
                .filter(|e| host_matches(&e.url))
                .filter_map(|e| origin_of(&e.url)),
        );
        origins.retain(|o| host_of(o).is_some_and(|h| !keep.keeps(&h)));
        // Partitioned storage: a frame's data under a forgotten page site, and a forgotten
        // site's frames under other pages (not under a page that is open now).
        let mut keys: Vec<(String, String)> = Vec::new();
        for (top, frames) in self.retention.frames.iter_mut() {
            let top_site = top.split_once("://").map_or(top.as_str(), |(_, s)| s);
            if open.contains(top_site) {
                continue;
            }
            let top_gone = sites.contains(top_site);
            frames.retain(|o| {
                let Some(h) = host_of(o) else {
                    return false;
                };
                let frame_site = site_of(&h);
                if keep.keeps(&h) || !(top_gone || sites.contains(&frame_site)) {
                    return true;
                }
                let site = if top_gone {
                    top_site.to_string()
                } else {
                    frame_site
                };
                keys.push((site, format!("{o}/^0{top}")));
                false
            });
        }
        self.retention.frames.retain(|_, f| !f.is_empty());

        // Every answer is counted before the first request goes out: a DevTools call can
        // fail (and answer) at once.
        let pane = self.retention_storage_pane();
        if pane.is_some() {
            wipe.waiting += origins.len() + keys.len();
        } else {
            for origin in std::mem::take(&mut origins) {
                tracing::warn!("retention: no page to clear {origin}'s storage through");
                let site = host_of(&origin).map(|h| site_of(&h)).unwrap_or_default();
                wipe.sites.entry(site).or_default().storage_failed += 1;
            }
            for (site, _) in std::mem::take(&mut keys) {
                wipe.sites.entry(site).or_default().storage_failed += 1;
            }
        }
        if !sites.is_empty() {
            wipe.waiting += 1;
        }
        self.retention.wipes.insert(id, wipe);
        if !sites.is_empty() {
            self.history.forget(Arc::new(host_matches), move |counts| {
                call_on_main(move |s| {
                    s.retention_answer(id, |w| {
                        for (url, n) in counts {
                            if let Some(h) = host_of(&url) {
                                w.sites.entry(site_of(&h)).or_default().history += n;
                            }
                        }
                    })
                })
            });
        }
        if let Some(pane) = pane {
            for (site, key) in keys {
                let params = serde_json::json!({"storageKey": key, "storageTypes": STORAGE_TYPES});
                self.with_browser_window(Some(pane), |s| {
                    s.devtools_call_in(
                        pane,
                        "Storage.clearDataForStorageKey",
                        params,
                        move |s, result| {
                            s.retention_answer(id, |w| {
                                let t = w.sites.entry(site).or_default();
                                match result {
                                    Ok(_) => t.storage += 1,
                                    Err(e) => {
                                        tracing::warn!("retention: clearing {key}: {e}");
                                        t.storage_failed += 1;
                                    }
                                }
                            })
                        },
                    )
                });
            }
            for origin in origins {
                let site = host_of(&origin).map(|h| site_of(&h)).unwrap_or_default();
                let params = serde_json::json!({"origin": origin, "storageTypes": STORAGE_TYPES});
                self.with_browser_window(Some(pane), |s| {
                    s.devtools_call_in(
                        pane,
                        "Storage.clearDataForOrigin",
                        params,
                        move |s, result| {
                            s.retention_answer(id, |w| {
                                let t = w.sites.entry(site).or_default();
                                match result {
                                    Ok(_) => t.storage += 1,
                                    Err(e) => {
                                        tracing::warn!("retention: clearing {origin}: {e}");
                                        t.storage_failed += 1;
                                    }
                                }
                            })
                        },
                    )
                });
            }
        }
        let sweep = Sweep {
            now,
            after,
            keep,
            open,
            forced,
            all_closed,
        };
        crate::cookies::sweep(sweep, move |report| {
            call_on_main(move |s| {
                if report.failed {
                    tracing::warn!("retention: the cookie store could not be visited");
                }
                s.retention.cookie_next = report.next;
                s.retention_answer(id, |w| {
                    for (site, n) in report.deleted {
                        w.sites.entry(site).or_default().cookies += n;
                    }
                })
            })
        });
    }

    /// A frame of browser `id` navigated to `url` (only while retention is on): remember
    /// its origin under the page's site, for the storage partitioned there.
    pub(super) fn retention_frame(&mut self, id: i32, url: &str) {
        let (Some(origin), Some(host)) = (origin_of(url), host_of(url)) else {
            return;
        };
        self.with_browser_window(Some(id), |s| {
            if s.pane_private(id) {
                return;
            }
            let Some(top) = s.pane_mut(id).map(|p| p.url.clone()) else {
                return;
            };
            let (Some(top_host), Ok(top_url)) = (host_of(&top), url::Url::parse(&top)) else {
                return;
            };
            let top_site = site_of(&top_host);
            let set = if site_of(&host) == top_site {
                // Same site: first-party storage, cleared with the site's origins.
                s.retention.origins.entry(top_site).or_default()
            } else {
                let key = format!("{}://{top_site}", top_url.scheme());
                s.retention.frames.entry(key).or_default()
            };
            if set.len() < FRAMES_PER_SITE {
                set.insert(origin);
            }
        });
    }

    /// A live pane of a non-private tab, whose DevTools session reaches the default
    /// profile's storage.
    fn retention_storage_pane(&self) -> Option<i32> {
        let live = |tabs: &Vec<Tab>| {
            tabs.iter()
                .flat_map(|t| t.panes())
                .find(|p| p.browser.is_some() && p.private.is_none())
                .map(|p| p.id)
        };
        live(&self.tabs).or_else(|| self.others.iter().find_map(|o| live(&o.tabs)))
    }

    /// One answer for wipe `id`; the last one finishes it: a log line per site, the
    /// records for `ermine://retention`, the next timer.
    fn retention_answer(&mut self, id: u64, f: impl FnOnce(&mut Wipe)) {
        let Some(wipe) = self.retention.wipes.get_mut(&id) else {
            return;
        };
        f(wipe);
        wipe.waiting -= 1;
        if wipe.waiting > 0 {
            return;
        }
        let Some(wipe) = self.retention.wipes.remove(&id) else {
            return;
        };
        let when = now_ms();
        let mut lines = Vec::new();
        for (site, tally) in wipe.sites {
            let line = format!("retention: forgot {site} ({})", tally.line());
            tracing::info!("{line}");
            lines.push(line);
            if self.retention.forgotten.len() >= KEPT_RECORDS {
                self.retention.forgotten.pop_front();
            }
            self.retention.forgotten.push_back(Forgotten {
                when,
                site,
                tally,
                why: wipe.why,
            });
        }
        if wipe.why == Why::Command {
            match lines.len() {
                0 => self.info("retention: nothing to forget".into()),
                1 => self.info(lines.remove(0)),
                n => self.info(format!("retention: forgot {n} sites (ermine://retention)")),
            }
        }
        self.retention_schedule();
    }

    /// `ermine://retention`.
    pub(super) fn page_retention(&self) -> crate::scheme::Page {
        use pages::esc;
        let after = self.retention_after();
        let keep = self.retention_keep();
        let now = now_ms();
        let mut body = String::from("<h1>Retention</h1>");
        if after == 0 {
            body.push_str(
                "<p class=\"desc\">Off: <code>content.retention.forget_after</code> is 0, so \
                 nothing is forgotten. <code>:retention-forget</code> still forgets on request.</p>",
            );
        } else {
            body.push_str(&format!(
                "<p class=\"desc\">Sites not kept are forgotten {} after their last page \
                 closed: cookies, site storage and history. The HTTP cache is shared by all \
                 sites and stays.</p>",
                esc(&span(after))
            ));
        }
        body.push_str("<h2>Kept</h2>");
        if keep.entries().is_empty() {
            body.push_str(
                "<p class=\"empty\">Nothing: <code>content.retention.keep</code> is empty.</p>",
            );
        } else {
            body.push_str("<ul>");
            for d in keep.entries() {
                body.push_str(&format!(
                    "<li><code>{}</code> and its subdomains</li>",
                    esc(d)
                ));
            }
            body.push_str("</ul>");
        }
        let open: BTreeSet<String> = self
            .retention_open_urls()
            .into_iter()
            .filter_map(host_of)
            .map(|h| site_of(&h))
            .collect();
        body.push_str("<h2>Open</h2>");
        if open.is_empty() {
            body.push_str("<p class=\"empty\">No site is open.</p>");
        } else {
            body.push_str(&format!(
                "<p>{}</p>",
                open.iter()
                    .map(|s| {
                        let kept = if keep.keeps(s) { " (kept)" } else { "" };
                        format!("<code>{}</code>{kept}", esc(s))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        body.push_str("<h2>Pending</h2>");
        let pending = self.retention.clock.pending(after, &keep);
        if pending.is_empty() {
            body.push_str("<p class=\"empty\">No site is waiting to be forgotten.</p>");
        } else {
            body.push_str("<table>");
            for (site, at) in &pending {
                body.push_str(&format!(
                    "<tr><td class=\"k\">{}</td><td>in {}</td></tr>",
                    esc(site),
                    esc(&span(at - now))
                ));
            }
            body.push_str("</table>");
        }
        if let Some(t) = self.retention.cookie_next.filter(|_| after > 0) {
            body.push_str(&format!(
                "<p class=\"desc\">Cookies of sites without a page of their own: the next one \
                 unused for {} goes in {}.</p>",
                esc(&span(after)),
                esc(&span(t - now))
            ));
        }
        body.push_str("<h2>Forgotten</h2>");
        if self.retention.forgotten.is_empty() {
            body.push_str("<p class=\"empty\">Nothing yet in this run.</p>");
        } else {
            body.push_str("<table>");
            for f in self.retention.forgotten.iter().rev() {
                body.push_str(&format!(
                    "<tr><td class=\"k\">{}</td><td><code>{}</code>: {} ({})</td></tr>",
                    esc(&pages::time_str(f.when / 1000)),
                    esc(&f.site),
                    esc(&f.tally.line()),
                    esc(f.why.text())
                ));
            }
            body.push_str("</table>");
        }
        pages::page("Retention", &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans() {
        assert_eq!(span(0), "0 s");
        assert_eq!(span(1), "1 s");
        assert_eq!(span(59_000), "59 s");
        assert_eq!(span(60_000), "1 min");
        assert_eq!(span(61_000), "2 min");
        assert_eq!(span(30 * 60_000), "30 min");
        assert_eq!(span(2 * 3_600_000 + 5 * 60_000), "2 h 5 min");
    }

    #[test]
    fn tally_lines() {
        let t = Tally {
            cookies: 4,
            storage: 2,
            storage_failed: 0,
            history: 12,
        };
        assert_eq!(t.line(), "cookies 4, storage, history 12");
        assert_eq!(Tally::default().line(), "nothing stored");
        let t = Tally {
            storage_failed: 1,
            ..Default::default()
        };
        assert_eq!(t.line(), "storage failed for 1 origins");
    }
}
