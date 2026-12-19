//! Phishing and malware warnings, the state the request hooks read (`content.safety.*`;
//! the decisions are `ermine_core::safety`, the shell's side is `shell/safety.rs`).
//!
//! - The block lists, `content.safety.allow`, the user's sign-in hosts and this run's
//!   "Continue once" exemptions sit behind a lock: CEF's IO thread reads them for every
//!   subresource (`block_subresource`), the main thread for navigations.
//! - The look-alike targets and the sites in the history live on the main thread
//!   (`on_before_browse` runs there): the common targets, `content.retention.keep` and the
//!   sites visited `FREQUENT` times or more, skeletons computed when one of them changes.
//! - The lists' cache is `safety-lists.dat` in the home directory, read with the block
//!   lists' caches at startup (`blocking::load_caches`, the same thread) and written by
//!   `rebuild`.

use ermine_core::config::Config;
use ermine_core::safety::lists::{self, Lists};
use ermine_core::safety::lookalike::{self, Targets};
use ermine_core::safety::{Kind, signin};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

/// A site visited this many times (all its URLs together) is a look-alike target.
pub const FREQUENT: u32 = 5;

/// Sites whose visits are counted at most. Past it the least visited of those under
/// `FREQUENT` go: a target (a site the user really visits) is never dropped for room.
const MAX_SITES: usize = 50_000;
/// Look-alike targets from the history at most (the most visited are kept).
const MAX_FREQUENT: usize = 5_000;

const LOOKALIKE: &str = "content.safety.lookalike";

#[derive(Default)]
struct Shared {
    lists: Lists,
    /// `content.safety.allow`, normalized domains.
    allow: Vec<String>,
    /// `content.safety.signin_hosts` as written.
    signin_hosts: Vec<String>,
    /// "Continue once": (host, what was waived), with when, for a day at most
    /// (`ermine_core::aging`) and `MAX_EXEMPT` at once.
    exempt: HashMap<(String, Kind), std::time::Instant>,
}

static SHARED: LazyLock<RwLock<Shared>> = LazyLock::new(|| RwLock::new(Shared::default()));

/// Look-alike state, main thread only.
#[derive(Default)]
struct Nav {
    on: bool,
    /// The config, for `get_for`, while a pattern sets `content.safety.lookalike`.
    patterns: Option<Config>,
    /// `content.retention.keep` as sites.
    keep: Vec<String>,
    /// Visits per site (by hash of the registrable domain) from the history, with when
    /// the site was last counted. At most `MAX_SITES`; a site under `FREQUENT` visits
    /// unvisited for a day is released (`sweep_visits`), a frequent one never is.
    visits: HashMap<u64, (u32, std::time::Instant)>,
    /// Sites visited `FREQUENT` times or more.
    frequent: Vec<String>,
    targets: Targets,
}

thread_local! {
    static NAV: RefCell<Nav> = RefCell::new(Nav::default());
}

pub fn cache_path() -> PathBuf {
    crate::ermine_dir().join("safety-lists.dat")
}

fn normalize_all(entries: &[String]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|e| ermine_core::retention::normalize_domain(e))
        .collect()
}

/// The config changed (or was loaded): the allow list, the sign-in hosts, the look-alike
/// switch and targets.
pub fn sync(config: &Config) {
    if let Ok(mut s) = SHARED.write() {
        s.allow = normalize_all(&config.get_str_list("content.safety.allow"));
        s.signin_hosts = config.get_str_list("content.safety.signin_hosts");
    }
    let keep: Vec<String> = normalize_all(&config.get_str_list("content.retention.keep"))
        .iter()
        .map(|d| crate::cookies::site_of(d))
        .collect();
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        n.on = config.get_bool(LOOKALIKE);
        n.patterns = (!config.pattern_values(LOOKALIKE).is_empty()).then(|| config.clone());
        if n.keep != keep || n.targets.is_empty() {
            n.keep = keep;
            rebuild_targets(&mut n);
        }
    });
}

fn rebuild_targets(n: &mut Nav) {
    let mut t = Targets::common();
    for d in n.keep.iter().chain(&n.frequent) {
        t.add(d, true);
    }
    n.targets = t;
}

/// The host of an http(s) URL as Chromium writes it (lowercase), without parsing.
fn http_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let host = if authority.starts_with('[') {
        authority
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

/// Whether look-alike checks make sense for `site`: a name with a public suffix, not an
/// IP address or a single label.
fn named_site(site: &str) -> bool {
    site.contains('.') && !site.starts_with('[') && site.parse::<std::net::IpAddr>().is_err()
}

/// The history finished loading: count visits per site.
pub fn history_loaded<'a>(entries: impl Iterator<Item = (&'a str, u32)>) {
    let t = std::time::Instant::now();
    let mut by_host: HashMap<&str, u32> = HashMap::new();
    for (url, visits) in entries {
        if let Some(h) = http_host(url) {
            *by_host.entry(h).or_default() += visits.max(1);
        }
    }
    let mut visits: HashMap<u64, u32> = HashMap::with_capacity(by_host.len());
    let mut sites: HashMap<u64, String> = HashMap::new();
    for (host, n) in by_host {
        let site = crate::cookies::site_of(host);
        if !named_site(&site) {
            continue;
        }
        let h = lists::hash(&site);
        *visits.entry(h).or_default() += n;
        sites.entry(h).or_insert(site);
    }
    let mut frequent: Vec<(u32, String)> = visits
        .iter()
        .filter(|(_, n)| **n >= FREQUENT)
        .filter_map(|(h, n)| sites.get(h).map(|s| (*n, s.clone())))
        .collect();
    frequent.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    frequent.truncate(MAX_FREQUENT);
    let frequent: Vec<String> = frequent.into_iter().map(|(_, s)| s).collect();
    let now = std::time::Instant::now();
    let mut visits: HashMap<u64, (u32, std::time::Instant)> =
        visits.into_iter().map(|(h, n)| (h, (n, now))).collect();
    bound_visits(&mut visits);
    tracing::debug!(
        sites = visits.len(),
        frequent = frequent.len(),
        ms = t.elapsed().as_secs_f64() * 1000.0,
        "safety: history sites counted"
    );
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        n.visits = visits;
        n.frequent = frequent;
        rebuild_targets(&mut n);
    });
}

/// A page was visited (`url` recorded in the history).
pub fn visited(url: &str) {
    let Some(host) = http_host(url) else { return };
    let site = crate::cookies::site_of(host);
    if !named_site(&site) {
        return;
    }
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        let now = std::time::Instant::now();
        let entry = n.visits.entry(lists::hash(&site)).or_insert((0, now));
        entry.0 += 1;
        entry.1 = now;
        let count = entry.0;
        if count == FREQUENT && n.frequent.len() < MAX_FREQUENT {
            n.targets.add(&site, true);
            n.frequent.push(site);
        }
        if n.visits.len() > MAX_SITES {
            bound_visits(&mut n.visits);
        }
    });
}

/// Keep `visits` at most `MAX_SITES` (down to 90%, so the next sites do not each cost a
/// scan): the least visited under `FREQUENT` go first, the least recently counted among
/// equals. Frequent sites are never dropped.
fn bound_visits(visits: &mut HashMap<u64, (u32, std::time::Instant)>) {
    if visits.len() <= MAX_SITES {
        return;
    }
    let target = MAX_SITES * 9 / 10;
    let mut rare: Vec<(u32, std::time::Instant, u64)> = visits
        .iter()
        .filter(|(_, (n, _))| *n < FREQUENT)
        .map(|(h, (n, t))| (*n, *t, *h))
        .collect();
    rare.sort();
    let extra = visits.len().saturating_sub(target).min(rare.len());
    for (_, _, h) in &rare[..extra] {
        visits.remove(h);
    }
}

/// The one-day rule for the visit counts: a site counted fewer than `FREQUENT` times and
/// not visited for a day is released (counted again from its next visit); targets stay.
/// How many went.
pub fn sweep_visits(now: std::time::Instant) -> usize {
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        let before = n.visits.len();
        n.visits
            .retain(|_, (c, t)| *c >= FREQUENT || !ermine_core::aging::expired(*t, now));
        before - n.visits.len()
    })
}

/// The history was cleared.
pub fn history_cleared() {
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        n.visits.clear();
        n.frequent.clear();
        rebuild_targets(&mut n);
    });
}

/// Counts for `ermine://security`: (targets, sites visited, frequent sites).
pub fn lookalike_counts() -> (usize, usize, usize) {
    NAV.with(|n| {
        let n = n.borrow();
        (n.targets.len(), n.visits.len(), n.frequent.len())
    })
}

/// Whether `host` is spared every check: allowed, a Microsoft sign-in host, one of the
/// user's sign-in hosts, or an Entra authority.
fn spared(s: &Shared, host: &str) -> bool {
    s.allow.iter().any(|d| ermine_core::safety::within(host, d))
        || signin::microsoft_signin_host(host)
        || signin::user_signin_host(host, &s.signin_hosts)
        || crate::entra::authorities().iter().any(|a| a == host)
}

/// Whether `host` is in `content.safety.allow`.
pub fn allowed(host: &str) -> bool {
    SHARED
        .read()
        .is_ok_and(|s| s.allow.iter().any(|d| ermine_core::safety::within(host, d)))
}

/// The user's `content.safety.signin_hosts`.
pub fn signin_hosts() -> Vec<String> {
    SHARED
        .read()
        .map(|s| s.signin_hosts.clone())
        .unwrap_or_default()
}

/// "Continue once" waivers held at most; past it the oldest goes.
const MAX_EXEMPT: usize = 256;

/// "Continue once": `kind` is waived for `host` until Ermine quits, or for a day (the
/// one-day rule: [`sweep`] releases it, and the warning comes again).
pub fn exempt(host: &str, kind: Kind) {
    exempt_at(host, kind, std::time::Instant::now());
}

fn exempt_at(host: &str, kind: Kind, now: std::time::Instant) {
    if let Ok(mut s) = SHARED.write() {
        s.exempt.insert((host.to_string(), kind), now);
        while s.exempt.len() > MAX_EXEMPT {
            let Some(oldest) = s
                .exempt
                .iter()
                .min_by_key(|(_, t)| **t)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            s.exempt.remove(&oldest);
        }
    }
}

pub fn exempted(host: &str, kind: Kind) -> bool {
    SHARED
        .read()
        .is_ok_and(|s| s.exempt.contains_key(&(host.to_string(), kind)))
}

/// The one-day rule for the waivers: those given a day ago go. How many went.
pub fn sweep(now: std::time::Instant) -> usize {
    let Ok(mut s) = SHARED.write() else {
        return 0;
    };
    let before = s.exempt.len();
    s.exempt
        .retain(|_, t| !ermine_core::aging::expired(*t, now));
    before - s.exempt.len()
}

/// Waivers held now (`ermine://version`).
pub fn exempt_count() -> usize {
    SHARED.read().map_or(0, |s| s.exempt.len())
}

/// What a navigation check found.
#[derive(Clone, Debug)]
pub enum Found {
    /// On a block list (its title).
    List { list: String },
    /// Imitates `target` (or no target: mixed scripts).
    Lookalike {
        domain: String,
        target: Option<String>,
        why: lookalike::Why,
    },
}

/// The verdict on a navigation.
#[derive(Debug)]
pub enum Verdict {
    Go,
    /// A frame from a listed host: cancelled, nothing shown.
    Cancel,
    /// A top-level navigation to warn about (`host`, what was found).
    Warn(String, Found),
}

/// A navigation of a main frame or a frame to `url` is about to start (main thread,
/// `on_before_browse`, redirects included).
pub fn navigation(url: &str, main_frame: bool) -> Verdict {
    let Some(host) = http_host(url) else {
        return Verdict::Go;
    };
    let host = host.trim_end_matches('.').to_string();
    {
        let Ok(s) = SHARED.read() else {
            return Verdict::Go;
        };
        if spared(&s, &host) {
            return Verdict::Go;
        }
        if !s.lists.all().is_empty()
            && !s.exempt.contains_key(&(host.clone(), Kind::List))
            && let Some(hit) = s.lists.url(url)
        {
            if !main_frame {
                return Verdict::Cancel;
            }
            let list = s.lists.all()[hit.0].title.clone();
            return Verdict::Warn(host, Found::List { list });
        }
        if !main_frame || s.exempt.contains_key(&(host.clone(), Kind::Lookalike)) {
            return Verdict::Go;
        }
    }
    let found = NAV.with(|n| {
        let n = n.borrow();
        let on = match &n.patterns {
            Some(config) => config
                .get_for(LOOKALIKE, Some(url))
                .as_bool()
                .unwrap_or(false),
            None => n.on,
        };
        if !on {
            return None;
        }
        let site = crate::cookies::site_of(&host);
        if !named_site(&site) || n.visits.contains_key(&lists::hash(&site)) {
            return None;
        }
        n.targets.check(&site).map(|m| Found::Lookalike {
            domain: lookalike::unicode(&site),
            target: m.target,
            why: m.why,
        })
    });
    match found {
        Some(f) => Verdict::Warn(host, f),
        None => Verdict::Go,
    }
}

/// Whether the lists hold anything (the resource handler is handed out for every
/// request then, to cancel subresources from listed hosts).
pub fn lists_loaded() -> bool {
    SHARED.read().is_ok_and(|s| !s.lists.is_empty())
}

/// A subresource request (CEF's IO thread): cancel it when its host is listed.
pub fn block_subresource(url: &str) -> bool {
    let Some(host) = http_host(url) else {
        return false;
    };
    let Ok(s) = SHARED.read() else { return false };
    if s.lists.is_empty() {
        return false;
    }
    s.lists.host(host).is_some()
        && !spared(&s, host)
        && !s.exempt.contains_key(&(host.to_string(), Kind::List))
}

/// What the lists hold, for `ermine://security`: (source, title, hosts, URLs, updated,
/// fetched) per list.
pub fn list_status() -> Vec<(String, String, usize, usize, String, u64)> {
    SHARED
        .read()
        .map(|s| {
            s.lists
                .all()
                .iter()
                .map(|l| {
                    (
                        l.source.clone(),
                        l.title.clone(),
                        l.hosts(),
                        l.urls(),
                        l.updated.clone(),
                        l.fetched,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Bytes the lists take.
pub fn list_bytes() -> usize {
    SHARED.read().map(|s| s.lists.bytes()).unwrap_or(0)
}

/// Keep only the lists `sources` names (the setting changed).
pub fn retain_sources(sources: &[String]) {
    if let Ok(mut s) = SHARED.write() {
        let kept: Vec<lists::List> = s
            .lists
            .all()
            .iter()
            .filter(|l| sources.contains(&l.source))
            .cloned()
            .collect();
        s.lists = Lists::new(kept);
    }
}

/// Read the cache (the startup thread `blocking::load_caches` runs), keeping the lists of
/// `configured` (`content.safety.lists`; nothing is read when it is empty). Returns the
/// cached lists' sources and the oldest download time, None when there is no usable cache.
pub fn load_cache(configured: &[String]) -> Option<(Vec<String>, u64)> {
    if configured.is_empty() {
        return None;
    }
    let bytes = std::fs::read(cache_path()).ok()?;
    let Some(lists) = Lists::decode(&bytes) else {
        tracing::warn!("{} is not a lists cache; ignored", cache_path().display());
        return None;
    };
    drop(bytes);
    let sources = lists.all().iter().map(|l| l.source.clone()).collect();
    let oldest = lists.all().iter().map(|l| l.fetched).min().unwrap_or(0);
    let lists = Lists::new(
        lists
            .all()
            .iter()
            .filter(|l| configured.contains(&l.source))
            .cloned()
            .collect(),
    );
    tracing::info!(
        lists = lists.all().len(),
        entries = lists.entries(),
        kib = lists.bytes() / 1024,
        "safety lists loaded from cache"
    );
    if let Ok(mut s) = SHARED.write() {
        s.lists = lists;
    }
    Some((sources, oldest))
}

/// A list download's outcome: its source and its text, or None when it failed (the
/// copy loaded before is kept).
pub type Fetched = (String, Option<String>);

/// Parse downloaded lists on a worker thread, write the cache, swap them in, and report
/// `(lists, hosts, URLs)`.
pub fn rebuild(
    fetched: Vec<Fetched>,
    report: impl FnOnce(Result<(usize, usize, usize), String>) + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("safety-build".into())
        .spawn(move || {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let old: Vec<lists::List> = SHARED
                .read()
                .map(|s| s.lists.all().to_vec())
                .unwrap_or_default();
            let mut out = Vec::new();
            for (source, text) in fetched {
                match text {
                    Some(text) => out.push(lists::parse(&source, &text, now)),
                    None => out.extend(old.iter().find(|l| l.source == source).cloned()),
                }
            }
            drop(old);
            let lists = Lists::new(out);
            let counts = (
                lists.all().len(),
                lists.all().iter().map(|l| l.hosts()).sum(),
                lists.all().iter().map(|l| l.urls()).sum(),
            );
            let path = cache_path();
            let tmp = path.with_extension("tmp");
            if let Err(e) =
                std::fs::write(&tmp, lists.encode()).and_then(|_| std::fs::rename(&tmp, &path))
            {
                return report(Err(format!("writing {}: {e}", path.display())));
            }
            if let Ok(mut s) = SHARED.write() {
                s.lists = lists;
            }
            report(Ok(counts));
        });
    if let Err(e) = spawned {
        tracing::error!("safety-build thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that set the global lists take turns.
    static SHARED_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The visit counts behind the look-alike targets: a rarely visited site goes after a
    /// day unvisited, a target (visited `FREQUENT` times) never does, and however many
    /// sites are visited the map stays under `MAX_SITES` with the targets in it.
    #[test]
    fn visit_counts_age_out_and_are_bounded_but_targets_stay() {
        let urls: Vec<(String, u32)> = vec![
            ("https://often.com/".into(), 9),
            ("https://once.com/".into(), 1),
        ];
        history_loaded(urls.iter().map(|(u, n)| (u.as_str(), *n)));
        assert_eq!(lookalike_counts().1, 2);
        let later = std::time::Instant::now() + ermine_core::aging::MAX_AGE;
        assert_eq!(sweep_visits(later), 1);
        assert_eq!(lookalike_counts(), (lookalike_counts().0, 1, 1));
        for i in 0..(MAX_SITES + 10_000) {
            visited(&format!("https://site{i}.com/"));
        }
        let (_, sites, frequent) = lookalike_counts();
        assert!(sites <= MAX_SITES, "{sites}");
        assert_eq!(frequent, 1);
        NAV.with(|n| assert!(n.borrow().visits.contains_key(&lists::hash("often.com"))));
    }

    /// A "Continue once" waiver goes after a day (the warning comes again), a newer one
    /// stays, and however many sites are waived the set stays bounded.
    #[test]
    fn waivers_age_out_and_are_bounded() {
        let _turn = SHARED_TESTS.lock().unwrap();
        let t0 = std::time::Instant::now();
        let day = ermine_core::aging::MAX_AGE;
        exempt_at("old.example", Kind::List, t0);
        exempt_at("new.example", Kind::List, t0 + day / 2);
        assert!(exempted("old.example", Kind::List));
        assert!(sweep(t0 + day) >= 1);
        assert!(!exempted("old.example", Kind::List));
        assert!(exempted("new.example", Kind::List));
        for i in 0..2000 {
            exempt_at(&format!("s{i}.example"), Kind::Lookalike, t0 + day);
        }
        assert!(exempt_count() <= MAX_EXEMPT);
        sweep(t0 + 10 * day);
        assert_eq!(exempt_count(), 0);
    }

    fn verdict(url: &str) -> &'static str {
        match navigation(url, true) {
            Verdict::Go => "go",
            Verdict::Cancel => "cancel",
            Verdict::Warn(_, Found::List { .. }) => "list",
            Verdict::Warn(_, Found::Lookalike { .. }) => "lookalike",
        }
    }

    #[test]
    fn navigation_verdicts() {
        let _turn = SHARED_TESTS.lock().unwrap();
        let mut config = Config::new();
        config
            .set(
                "content.safety.allow",
                ermine_core::config::Value::List(vec![ermine_core::config::Value::Str(
                    "allowed.example".into(),
                )]),
                None,
                ermine_core::config::Scope::Temp,
            )
            .unwrap();
        sync(&config);
        // A list that names Microsoft's sign-in host by mistake never stops it.
        let list = lists::parse(
            "test",
            "||evil.example^\n||login.microsoftonline.com^\n||allowed.example^\n",
            0,
        );
        SHARED.write().unwrap().lists = Lists::new(vec![list]);
        assert_eq!(verdict("https://evil.example/x"), "list");
        assert_eq!(verdict("https://a.evil.example/x"), "list");
        assert!(matches!(
            navigation("https://evil.example/", false),
            Verdict::Cancel
        ));
        assert_eq!(
            verdict("https://login.microsoftonline.com/common/oauth2"),
            "go"
        );
        assert_eq!(verdict("https://allowed.example/"), "go");
        assert!(block_subresource("https://evil.example/x.js"));
        assert!(!block_subresource("https://login.microsoftonline.com/x.js"));
        exempt("evil.example", Kind::List);
        assert_eq!(verdict("https://evil.example/x"), "go");
        assert!(!block_subresource("https://evil.example/x.js"));
        // Look-alikes: the common targets, never the real sites or a visited domain.
        assert_eq!(verdict("https://rnicrosoft.com/"), "lookalike");
        assert_eq!(verdict("https://www.g00gle.com/"), "lookalike");
        assert_eq!(verdict("https://xn--pypal-4ve.com/"), "lookalike");
        for real in [
            "https://microsoft.com/",
            "https://login.microsoftonline.com/",
            "https://www.office.com/",
            "https://rust-lang.github.io/book/",
            "https://github.com/",
            "http://localhost:8080/",
            "http://127.0.0.1/",
            "ermine://start",
        ] {
            assert_eq!(verdict(real), "go", "{real}");
        }
        visited("https://www.g00gle.com/search");
        assert_eq!(verdict("https://www.g00gle.com/"), "go", "visited before");
        // A site visited often becomes a target.
        for i in 0..FREQUENT {
            visited(&format!("https://www.ermine-test.com/{i}"));
        }
        assert_eq!(verdict("https://ermlne-test.com/"), "lookalike");
        assert_eq!(verdict("https://other.ermine-test.com/"), "go");
        history_cleared();
        assert_eq!(verdict("https://ermlne-test.com/"), "go");
        SHARED.write().unwrap().lists = Lists::default();
        SHARED.write().unwrap().exempt.clear();
    }

    #[test]
    fn hosts_without_parsing() {
        assert_eq!(http_host("https://a.example/x"), Some("a.example"));
        assert_eq!(http_host("http://u:p@a.example:8080/x"), Some("a.example"));
        assert_eq!(http_host("https://a.example?x"), Some("a.example"));
        assert_eq!(http_host("https://[::1]:80/"), Some("[::1]:80"));
        assert_eq!(http_host("ermine://start"), None);
        assert_eq!(http_host("https:///x"), None);
        assert!(named_site("example.com"));
        assert!(!named_site("localhost"));
        assert!(!named_site("127.0.0.1"));
    }

    /// The memory and time the default lists take (docs/PERFORMANCE.md):
    /// `ERMINE_BENCH_LISTS=DIR cargo test --release -p ermine-app safety_lists_cost --
    /// --ignored --nocapture`, DIR holding the downloaded list files (`*.txt`).
    #[test]
    #[ignore]
    fn safety_lists_cost() {
        let dir = PathBuf::from(std::env::var("ERMINE_BENCH_LISTS").unwrap());
        let mut all = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "txt") {
                let text = std::fs::read_to_string(&path).unwrap();
                let t = std::time::Instant::now();
                let l = lists::parse(&path.display().to_string(), &text, 0);
                eprintln!(
                    "{}: {} hosts, {} URLs, {} KiB as hashes ({} KiB of text), parsed in {:?}",
                    path.file_name().unwrap().to_string_lossy(),
                    l.hosts(),
                    l.urls(),
                    l.bytes() / 1024,
                    text.len() / 1024,
                    t.elapsed()
                );
                all.push(l);
            }
        }
        let lists = Lists::new(all);
        let urls: Vec<String> = (0..2000)
            .map(|i| {
                format!(
                    "https://cdn{}.example.org/assets/{i}/x.png?v={i}&w=1",
                    i % 7
                )
            })
            .collect();
        let t = std::time::Instant::now();
        let hits = urls.iter().filter(|u| lists.url(u).is_some()).count();
        eprintln!(
            "url check: {:?} per URL ({hits} hits); host check: {:?}",
            t.elapsed() / urls.len() as u32,
            {
                let t = std::time::Instant::now();
                for u in &urls {
                    std::hint::black_box(lists.host(http_host(u).unwrap()));
                }
                t.elapsed() / urls.len() as u32
            }
        );
    }
}
