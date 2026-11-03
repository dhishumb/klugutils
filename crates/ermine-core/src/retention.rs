//! Data retention (`content.retention.forget_after`, `content.retention.keep`): keep the
//! cookies, site storage and history of chosen sites, forget every other site a while
//! after its last page closed.
//!
//! The unit is the *site*, a registrable domain (eTLD+1: `example.co.uk` for
//! `mail.example.co.uk`; an IP address or a single-label host is its own site). The shell
//! computes sites with the public-suffix list it already carries (the adblock engine's);
//! this module takes them as plain strings.
//!
//! - A site is *open* while a page of it is shown in a non-private window. Its clock starts
//!   when it stops being open ([`Clock::set_open`]); at startup, a site in the history
//!   that is not open starts from its last visit ([`Clock::seen`]).
//! - A site is *due* `forget_after` after its clock started ([`Clock::due`]); the shell
//!   then deletes its cookies, storage and history rows, except those of kept hosts.
//! - Cookies are decided one by one ([`Sweep::cookie`]): a cookie whose domain is not kept,
//!   whose site is not open and whose last access is older than `forget_after` goes. This
//!   covers sites that were never a page of their own (third-party frames).
//!
//! The keep list ([`Keep`]) matches on dot boundaries: `github.com` keeps `github.com`
//! and every subdomain, `gist.github.com` only that host and its subdomains.
//!
//! Times are Unix milliseconds; `after` is a duration in milliseconds, 0 meaning off.

use std::collections::{BTreeMap, BTreeSet};

/// The keep list, normalized: lowercase domains without leading dots or wildcards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keep {
    domains: Vec<String>,
}

impl Keep {
    /// From `content.retention.keep`. Entries that are not domains (empty, a bare `*`)
    /// are dropped; `.github.com`, `*.github.com` and `https://github.com/` all mean
    /// `github.com`.
    pub fn new<S: AsRef<str>>(entries: &[S]) -> Keep {
        let mut domains: Vec<String> = entries
            .iter()
            .filter_map(|e| normalize_domain(e.as_ref()))
            .collect();
        domains.sort();
        domains.dedup();
        Keep { domains }
    }

    pub fn entries(&self) -> &[String] {
        &self.domains
    }

    /// Whether `host` (a host, or a cookie domain with its leading dot) is kept: it is a
    /// listed domain or under one.
    pub fn keeps(&self, host: &str) -> bool {
        let host = host.trim_start_matches('.').trim_end_matches('.');
        if host.is_empty() {
            return false;
        }
        let host = host.to_ascii_lowercase();
        self.domains.iter().any(|d| within(&host, d))
    }
}

/// A keep-list entry or a command argument as a bare lowercase domain: no scheme, path,
/// port, leading dots or `*.`. None when nothing is left.
pub fn normalize_domain(entry: &str) -> Option<String> {
    let mut s = entry.trim();
    if let Some((_, rest)) = s.split_once("://") {
        s = rest;
    }
    s = s.split(['/', '?', '#']).next().unwrap_or("");
    s = s.rsplit('@').next().unwrap_or(s);
    // A port, but not the colons of a bracketed IPv6 address.
    if s.starts_with('[') {
        if let Some(end) = s.find(']') {
            s = &s[..=end];
        }
    } else if let Some((h, _)) = s.rsplit_once(':') {
        s = h;
    }
    let s = s.trim_start_matches("*.").trim_start_matches('.');
    let s = s.trim_end_matches('.');
    if s.is_empty() || s.contains('*') || s.contains(char::is_whitespace) {
        return None;
    }
    Some(s.to_ascii_lowercase())
}

/// `host` is `domain` or a subdomain of it (dot boundaries: `notgithub.com` is not under
/// `github.com`). Both lowercase, without leading dots.
pub fn within(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

/// The lowercase host of an `http`/`https` URL; None for every other scheme (`ermine:`,
/// `file:`, `about:`, `data:`), which has no site data to forget.
pub fn host_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    u.host_str()
        .filter(|h| !h.is_empty())
        .map(|h| h.to_ascii_lowercase())
}

/// The origin (`https://mail.example.com`, with a port when it is not the default) of an
/// `http`/`https` URL, as DevTools' `Storage.clearDataForOrigin` takes it.
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let origin = u.origin().ascii_serialization();
    (origin != "null").then_some(origin)
}

/// When each site stopped being open. Sites are opaque strings here.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    open: BTreeSet<String>,
    /// Sites not open, with the time their clock started.
    closed: BTreeMap<String, i64>,
}

impl Clock {
    pub fn new() -> Clock {
        Clock::default()
    }

    /// The sites shown now. A site that was open and is not any more starts its clock at
    /// `now`; a site that is open again stops it.
    pub fn set_open(&mut self, now: i64, open: BTreeSet<String>) {
        for site in self.open.difference(&open) {
            self.closed.insert(site.clone(), now);
        }
        for site in &open {
            self.closed.remove(site);
        }
        self.open = open;
    }

    /// A site last seen at `at` (its last history visit, at startup): its clock starts
    /// then, unless it is open or a later start is known.
    pub fn seen(&mut self, site: &str, at: i64) {
        if self.open.contains(site) {
            return;
        }
        let t = self.closed.entry(site.to_string()).or_insert(at);
        *t = (*t).max(at);
    }

    pub fn open(&self) -> &BTreeSet<String> {
        &self.open
    }

    /// Sites whose clock runs, with its start (kept ones included).
    pub fn closed(&self) -> impl Iterator<Item = (&str, i64)> {
        self.closed.iter().map(|(s, &t)| (s.as_str(), t))
    }

    pub fn is_open(&self, site: &str) -> bool {
        self.open.contains(site)
    }

    /// The site's data was forgotten: its clock stops until it is open and closed again.
    pub fn forget(&mut self, site: &str) {
        self.closed.remove(site);
    }

    /// Stop tracking everything (retention was turned off).
    pub fn clear(&mut self) {
        self.open.clear();
        self.closed.clear();
    }

    /// Sites whose clock runs and that are not kept, with their expiry, soonest first.
    pub fn pending(&self, after: i64, keep: &Keep) -> Vec<(String, i64)> {
        if after <= 0 {
            return Vec::new();
        }
        let mut v: Vec<(String, i64)> = self
            .closed
            .iter()
            .filter(|(site, _)| !keep.keeps(site))
            .map(|(site, &t)| (site.clone(), t.saturating_add(after)))
            .collect();
        v.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Sites to forget at `now`.
    pub fn due(&self, now: i64, after: i64, keep: &Keep) -> Vec<String> {
        self.pending(after, keep)
            .into_iter()
            .take_while(|(_, at)| *at <= now)
            .map(|(site, _)| site)
            .collect()
    }

    /// The earliest expiry, for the shell's timer.
    pub fn next_expiry(&self, after: i64, keep: &Keep) -> Option<i64> {
        self.pending(after, keep).first().map(|(_, at)| *at)
    }
}

/// What one pass over the cookie store decides on, built on the main thread and read on
/// CEF's thread.
#[derive(Clone, Debug, Default)]
pub struct Sweep {
    pub now: i64,
    /// `forget_after` in milliseconds; 0 deletes nothing by age.
    pub after: i64,
    pub keep: Keep,
    /// Sites shown now: their cookies stay, however old.
    pub open: BTreeSet<String>,
    /// Sites forgotten on request (`:retention-forget DOMAIN`): every cookie not kept goes,
    /// open or not, however recent.
    pub forced: BTreeSet<String>,
    /// `:retention-forget` without a domain: every cookie not kept and not of an open site.
    pub all_closed: bool,
}

/// A cookie's fate in a [`Sweep`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Keep,
    Delete,
    /// Not yet: it expires at this time unless something reads it before.
    Later(i64),
}

impl Sweep {
    /// The verdict on a cookie for `domain` (maybe with a leading dot), whose site is
    /// `site`, last read or written at `last_access`.
    pub fn cookie(&self, domain: &str, site: &str, last_access: i64) -> Verdict {
        if self.keep.keeps(domain) {
            return Verdict::Keep;
        }
        if self.forced.contains(site) {
            return Verdict::Delete;
        }
        if self.open.contains(site) {
            return Verdict::Keep;
        }
        if self.all_closed {
            return Verdict::Delete;
        }
        if self.after <= 0 {
            return Verdict::Keep;
        }
        let at = last_access.saturating_add(self.after);
        if at <= self.now {
            Verdict::Delete
        } else {
            Verdict::Later(at)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn set(sites: &[&str]) -> BTreeSet<String> {
        sites.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn keep_matches_subdomains_on_dot_boundaries() {
        let keep = Keep::new(&["github.com"]);
        assert!(keep.keeps("github.com"));
        assert!(keep.keeps("gist.github.com"));
        assert!(keep.keeps("a.b.github.com"));
        assert!(keep.keeps(".github.com"));
        assert!(keep.keeps("GitHub.COM"));
        assert!(!keep.keeps("notgithub.com"));
        assert!(!keep.keeps("github.com.evil.example"));
        assert!(!keep.keeps("com"));
        assert!(!keep.keeps(""));
        // A subdomain entry keeps only its own subtree.
        let keep = Keep::new(&["gist.github.com"]);
        assert!(keep.keeps("gist.github.com"));
        assert!(keep.keeps("x.gist.github.com"));
        assert!(!keep.keeps("github.com"));
        assert!(!keep.keeps(".github.com"));
    }

    #[test]
    fn keep_entries_are_normalized() {
        let keep = Keep::new(&[
            ".Example.com",
            "*.office.com",
            "https://login.microsoftonline.com/common",
            "127.0.0.1",
            "localhost:8080",
            "",
            "*",
            "  ",
        ]);
        assert_eq!(
            keep.entries(),
            [
                "127.0.0.1",
                "example.com",
                "localhost",
                "login.microsoftonline.com",
                "office.com"
            ]
        );
        assert!(keep.keeps("www.example.com"));
        assert!(keep.keeps("example.com"));
        assert!(keep.keeps("outlook.office.com"));
        assert!(keep.keeps("127.0.0.1"));
        assert!(!keep.keeps("127.0.0.2"));
        assert!(!keep.keeps("microsoftonline.com"));
        assert_eq!(normalize_domain("[::1]:443"), Some("[::1]".into()));
        assert_eq!(normalize_domain("example.com."), Some("example.com".into()));
    }

    #[test]
    fn hosts_and_origins() {
        assert_eq!(
            host_of("https://Mail.Example.com/x?y"),
            Some("mail.example.com".into())
        );
        assert_eq!(host_of("http://127.0.0.1:8000/"), Some("127.0.0.1".into()));
        assert_eq!(host_of("ermine://start"), None);
        assert_eq!(host_of("file:///etc/hosts"), None);
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(
            origin_of("http://localhost:8000/land/a"),
            Some("http://localhost:8000".into())
        );
        assert_eq!(
            origin_of("https://example.com:443/"),
            Some("https://example.com".into())
        );
        assert_eq!(origin_of("data:text/html,x"), None);
    }

    #[test]
    fn closing_starts_the_clock() {
        let keep = Keep::default();
        let mut c = Clock::new();
        c.set_open(0, set(&["a.com", "b.com"]));
        assert_eq!(c.next_expiry(30 * MIN, &keep), None);
        c.set_open(5 * MIN, set(&["b.com"]));
        assert_eq!(c.next_expiry(30 * MIN, &keep), Some(35 * MIN));
        assert!(c.due(34 * MIN, 30 * MIN, &keep).is_empty());
        assert_eq!(c.due(35 * MIN, 30 * MIN, &keep), vec!["a.com"]);
        // Forgotten: nothing more is pending for it.
        c.forget("a.com");
        assert_eq!(c.next_expiry(30 * MIN, &keep), None);
    }

    #[test]
    fn an_open_site_never_expires() {
        let keep = Keep::default();
        let mut c = Clock::new();
        c.set_open(0, set(&["a.com"]));
        assert!(c.due(i64::MAX, MIN, &keep).is_empty());
        // Neither does a history visit seed it while it is open.
        c.seen("a.com", 0);
        assert!(c.due(i64::MAX, MIN, &keep).is_empty());
        assert!(c.is_open("a.com"));
    }

    #[test]
    fn reopening_resets_the_clock() {
        let keep = Keep::default();
        let mut c = Clock::new();
        c.set_open(0, set(&["a.com"]));
        c.set_open(MIN, set(&[]));
        assert_eq!(c.next_expiry(30 * MIN, &keep), Some(31 * MIN));
        // Opened again 20 minutes later: nothing is pending while it shows.
        c.set_open(21 * MIN, set(&["a.com"]));
        assert!(c.due(31 * MIN, 30 * MIN, &keep).is_empty());
        assert_eq!(c.next_expiry(30 * MIN, &keep), None);
        // Closed again: a full period from the second close.
        c.set_open(25 * MIN, set(&[]));
        assert!(c.due(31 * MIN, 30 * MIN, &keep).is_empty());
        assert_eq!(c.next_expiry(30 * MIN, &keep), Some(55 * MIN));
    }

    #[test]
    fn kept_sites_are_never_due() {
        let keep = Keep::new(&["b.com"]);
        let mut c = Clock::new();
        c.set_open(0, set(&["a.com", "b.com"]));
        c.set_open(0, set(&[]));
        assert_eq!(c.due(MIN, MIN, &keep), vec!["a.com"]);
        assert_eq!(c.pending(MIN, &keep), vec![("a.com".to_string(), MIN)]);
        // A site only partly kept is due; the shell spares the kept hosts in it.
        let keep = Keep::new(&["gist.a.com"]);
        assert_eq!(c.due(MIN, MIN, &keep), vec!["a.com", "b.com"]);
    }

    #[test]
    fn off_means_nothing_is_due() {
        let keep = Keep::default();
        let mut c = Clock::new();
        c.set_open(0, set(&["a.com"]));
        c.set_open(0, set(&[]));
        assert!(c.due(i64::MAX, 0, &keep).is_empty());
        assert_eq!(c.next_expiry(0, &keep), None);
    }

    #[test]
    fn startup_seeds_from_history() {
        let keep = Keep::new(&["kept.com"]);
        let mut c = Clock::new();
        // The restored session shows c.com.
        c.set_open(100 * MIN, set(&["c.com"]));
        c.seen("a.com", 10 * MIN);
        c.seen("a.com", 50 * MIN); // the latest visit counts
        c.seen("a.com", 20 * MIN);
        c.seen("b.com", 90 * MIN);
        c.seen("c.com", 0);
        c.seen("kept.com", 0);
        let now = 100 * MIN;
        assert_eq!(c.due(now, 30 * MIN, &keep), vec!["a.com"]);
        assert_eq!(
            c.pending(30 * MIN, &keep),
            vec![
                ("a.com".to_string(), 80 * MIN),
                ("b.com".to_string(), 120 * MIN)
            ]
        );
    }

    #[test]
    fn cookie_verdicts() {
        let sweep = Sweep {
            now: 100 * MIN,
            after: 30 * MIN,
            keep: Keep::new(&["kept.com", "sub.part.com"]),
            open: set(&["open.com"]),
            ..Default::default()
        };
        // Old enough, not kept, not open.
        assert_eq!(
            sweep.cookie(".tracker.net", "tracker.net", 70 * MIN),
            Verdict::Delete
        );
        // Read recently (a frame on an open site): later.
        assert_eq!(
            sweep.cookie("tracker.net", "tracker.net", 80 * MIN),
            Verdict::Later(110 * MIN)
        );
        assert_eq!(sweep.cookie(".kept.com", "kept.com", 0), Verdict::Keep);
        assert_eq!(sweep.cookie("www.kept.com", "kept.com", 0), Verdict::Keep);
        assert_eq!(sweep.cookie(".open.com", "open.com", 0), Verdict::Keep);
        // Part of a site kept: the kept host stays, the rest goes.
        assert_eq!(sweep.cookie("sub.part.com", "part.com", 0), Verdict::Keep);
        assert_eq!(sweep.cookie(".part.com", "part.com", 0), Verdict::Delete);
        // Off: nothing goes by age.
        let off = Sweep {
            after: 0,
            ..sweep.clone()
        };
        assert_eq!(off.cookie(".tracker.net", "tracker.net", 0), Verdict::Keep);
    }

    #[test]
    fn forced_and_all_closed_sweeps() {
        let base = Sweep {
            now: 100 * MIN,
            after: 0,
            keep: Keep::new(&["kept.com"]),
            open: set(&["open.com"]),
            ..Default::default()
        };
        let forced = Sweep {
            forced: set(&["open.com", "a.com"]),
            ..base.clone()
        };
        // Explicitly forgotten: open or recent does not matter, kept still does.
        assert_eq!(
            forced.cookie(".open.com", "open.com", 100 * MIN),
            Verdict::Delete
        );
        assert_eq!(forced.cookie("a.com", "a.com", 100 * MIN), Verdict::Delete);
        assert_eq!(forced.cookie("b.com", "b.com", 0), Verdict::Keep);
        assert_eq!(forced.cookie("kept.com", "kept.com", 0), Verdict::Keep);
        let all = Sweep {
            all_closed: true,
            ..base
        };
        assert_eq!(all.cookie("b.com", "b.com", 100 * MIN), Verdict::Delete);
        assert_eq!(all.cookie(".open.com", "open.com", 0), Verdict::Keep);
        assert_eq!(all.cookie("kept.com", "kept.com", 0), Verdict::Keep);
    }
}
