//! Known-bad hosts and URLs (`content.safety.lists`).
//!
//! A list is text in one of the formats block lists come in: adblock syntax as
//! malware-filter publishes it (`||host^`, `||host/path^$all`, bare hosts), a hosts file
//! (`0.0.0.0 host`), or plain hosts and URLs one per line. Every entry is a host (it and its
//! subdomains are listed) or a URL (`host/path?query`: a URL is listed when its host is
//! that host or under it and the rest of it starts with the entry's, up to a separator,
//! adblock's `^`). Entries with wildcards, exceptions (`@@`) and cosmetic rules are skipped.
//!
//! Each entry is kept as the 64-bit FNV-1a hash of its lowercase text, in a sorted vector
//! per list: 8 bytes an entry whatever its length (malware-filter's URLhaus list has URLs
//! of 100 bytes and more), found by binary search. Two different entries share a hash with
//! a probability of about 2^-64 per pair, so a false match is not a practical concern.
//!
//! [`Lists::encode`]/[`Lists::decode`] are the cache file's format.

use std::collections::BTreeSet;

/// FNV-1a, 64 bits.
#[derive(Clone, Copy)]
struct Fnv(u64);

impl Fnv {
    const START: Fnv = Fnv(0xcbf2_9ce4_8422_2325);

    fn push(self, b: u8) -> Fnv {
        Fnv((self.0 ^ b as u64).wrapping_mul(0x0100_0000_01b3))
    }

    fn bytes(self, s: &[u8]) -> Fnv {
        s.iter().fold(self, |h, &b| h.push(b))
    }
}

/// The hash an entry is kept as (`text` already lowercase).
pub fn hash(text: &str) -> u64 {
    Fnv::START.bytes(text.as_bytes()).0
}

/// One downloaded list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    /// Where it came from (the URL in `content.safety.lists`).
    pub source: String,
    /// Its `Title:` header, else the last part of its URL.
    pub title: String,
    /// Its `Updated:` header, as written.
    pub updated: String,
    /// When it was downloaded (Unix seconds).
    pub fetched: u64,
    hosts: Vec<u64>,
    urls: Vec<u64>,
}

impl List {
    pub fn hosts(&self) -> usize {
        self.hosts.len()
    }

    pub fn urls(&self) -> usize {
        self.urls.len()
    }

    /// Bytes of the hash vectors.
    pub fn bytes(&self) -> usize {
        (self.hosts.capacity() + self.urls.capacity()) * 8
    }

    fn has_host(&self, h: u64) -> bool {
        self.hosts.binary_search(&h).is_ok()
    }

    fn has_url(&self, h: u64) -> bool {
        self.urls.binary_search(&h).is_ok()
    }
}

/// A list's text read into entries: what [`parse`] makes of one line.
#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    Host(String),
    Url(String),
}

/// The last part of a list's URL, as a name for a list without a `Title:`.
fn name_of(source: &str) -> String {
    let path = source.split(['?', '#']).next().unwrap_or(source);
    let last = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    if last.is_empty() {
        source.to_string()
    } else {
        last.to_string()
    }
}

/// A header line's value: `! Title: X` or `# Title: X`.
fn header<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(['!', '#'])?.trim_start();
    let value = rest.strip_prefix(name)?.strip_prefix(':')?;
    Some(value.trim())
}

/// Whether `s` is an IP address as hosts files start their lines with.
fn is_ip(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
}

/// Whether `host` can be a hostname: letters, digits, `.-_`, a bracketed IPv6 address or
/// a port. Names hosts files reserve (`localhost`) are not.
fn plausible_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
        && !host.starts_with('.')
        && !matches!(
            host,
            "localhost" | "localhost.localdomain" | "local" | "broadcasthost" | "0.0.0.0"
        )
        && !host.starts_with("ip6-")
}

/// One line of a list as an entry, or None for comments, headers, rules this module does
/// not hold (exceptions, cosmetic filters, wildcards) and noise.
pub fn parse_line(line: &str) -> Vec<Entry> {
    let line = line.trim();
    if line.is_empty()
        || line.starts_with(['!', '#', '['])
        || line.starts_with("@@")
        || line.contains("##")
        || line.contains("#@#")
        || line.contains("#?#")
    {
        return Vec::new();
    }
    // A hosts file: `0.0.0.0 host [host...] [# comment]`.
    let mut words = line.split_whitespace();
    if let Some(first) = words.next()
        && line.contains(char::is_whitespace)
    {
        if !is_ip(first) {
            return Vec::new();
        }
        return words
            .take_while(|w| !w.starts_with('#'))
            .map(|w| w.trim_end_matches('.').to_ascii_lowercase())
            .filter(|h| plausible_host(h))
            .map(Entry::Host)
            .collect();
    }
    let mut s = line;
    // Options (`$all`, `$document`), then the anchors.
    if let Some(i) = s.find('$') {
        s = &s[..i];
    }
    s = s.strip_prefix("||").unwrap_or(s);
    s = s.strip_prefix('|').unwrap_or(s);
    for scheme in ["https://", "http://"] {
        if s.get(..scheme.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
        {
            s = &s[scheme.len()..];
        }
    }
    s = s.trim_end_matches('|');
    s = s.strip_suffix('^').unwrap_or(s);
    if s.is_empty() || s.contains(['*', '^', ' ']) {
        return Vec::new();
    }
    let s = s.replace("&amp;", "&").to_ascii_lowercase();
    let s = s.split('#').next().unwrap_or("").to_string();
    match s.find(['/', '?']) {
        Some(i) => {
            let host = s[..i].trim_end_matches('.');
            if !plausible_host(host) {
                Vec::new()
            } else if &s[i..] == "/" {
                // `host/` is the host.
                vec![Entry::Host(host.to_string())]
            } else {
                vec![Entry::Url(format!("{host}{}", &s[i..]))]
            }
        }
        None => {
            let host = s.trim_end_matches('.');
            if plausible_host(host) {
                vec![Entry::Host(host.to_string())]
            } else {
                Vec::new()
            }
        }
    }
}

/// `s` cut to at most `max` bytes, on a character boundary.
fn cut(s: &str, max: usize) -> String {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Read a downloaded list. `source` is its URL, `fetched` the download time.
pub fn parse(source: &str, text: &str, fetched: u64) -> List {
    let mut title = None;
    let mut updated = String::new();
    let mut hosts = BTreeSet::new();
    let mut urls = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with(['!', '#']) {
            if title.is_none()
                && let Some(t) = header(line, "Title")
            {
                title = Some(t.to_string());
            }
            if updated.is_empty()
                && let Some(u) = header(line, "Updated")
            {
                updated = u.to_string();
            }
            continue;
        }
        for entry in parse_line(line) {
            match entry {
                Entry::Host(h) => hosts.insert(hash(&h)),
                Entry::Url(u) => urls.insert(hash(&u)),
            };
        }
    }
    let title = title
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| name_of(source));
    List {
        source: cut(source, 4096),
        title: cut(&title, 200),
        updated: cut(&updated, 100),
        fetched,
        hosts: hosts.into_iter().collect(),
        urls: urls.into_iter().collect(),
    }
}

/// What matched: the list's index in [`Lists::all`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit(pub usize);

/// adblock's separator (`^`): anything but a letter, a digit or one of `_-.%`.
fn separator(b: u8) -> bool {
    !(b.is_ascii_alphanumeric() || b"_-.%".contains(&b))
}

/// `host` and its parent domains: `a.b.example.com`, `b.example.com`, `example.com`.
/// An IP address has no parents.
fn host_chain(host: &str) -> impl Iterator<Item = &str> {
    let parents = !is_ip(host.trim_start_matches('[').trim_end_matches(']'));
    let more = host
        .match_indices('.')
        .map(move |(i, _)| &host[i + 1..])
        .filter(move |rest| parents && rest.contains('.'));
    std::iter::once(host).chain(more)
}

/// The URL split as list entries are written: lowercase host (no port, no user info) and
/// the rest from the port or path on, without the fragment. None for other schemes.
fn url_parts(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss"
    ) {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host_end = if authority.starts_with('[') {
        authority.find(']').map_or(authority.len(), |i| i + 1)
    } else {
        authority.find(':').unwrap_or(authority.len())
    };
    let host = authority[..host_end]
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let tail = format!("{}{}", &authority[host_end..], &rest[end..]).to_ascii_lowercase();
    Some((host, tail))
}

/// All lists, in `content.safety.lists` order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lists {
    lists: Vec<List>,
}

impl Lists {
    pub fn new(lists: Vec<List>) -> Lists {
        Lists { lists }
    }

    pub fn all(&self) -> &[List] {
        &self.lists
    }

    pub fn is_empty(&self) -> bool {
        self.lists
            .iter()
            .all(|l| l.hosts.is_empty() && l.urls.is_empty())
    }

    /// Entries over all lists.
    pub fn entries(&self) -> usize {
        self.lists.iter().map(|l| l.hosts() + l.urls()).sum()
    }

    /// Bytes of all hash vectors.
    pub fn bytes(&self) -> usize {
        self.lists.iter().map(List::bytes).sum()
    }

    /// Whether `host` (lowercase) or a parent domain of it is listed.
    pub fn host(&self, host: &str) -> Option<Hit> {
        if self.lists.is_empty() {
            return None;
        }
        for h in host_chain(host) {
            let h = hash(h);
            if let Some(i) = self.lists.iter().position(|l| l.has_host(h)) {
                return Some(Hit(i));
            }
        }
        None
    }

    /// Whether `url` is listed: its host, or the URL as a listed URL's continuation.
    pub fn url(&self, url: &str) -> Option<Hit> {
        if self.lists.is_empty() {
            return None;
        }
        let (host, tail) = url_parts(url)?;
        if let Some(hit) = self.host(&host) {
            return Some(hit);
        }
        if self.lists.iter().all(|l| l.urls.is_empty()) {
            return None;
        }
        let tail = tail.as_bytes();
        for h in host_chain(&host) {
            let mut fnv = Fnv::START.bytes(h.as_bytes());
            for (i, &b) in tail.iter().enumerate() {
                fnv = fnv.push(b);
                // An entry ends where a separator follows, or at the end; and holds at
                // least the path's first character.
                let boundary = tail.get(i + 1).is_none_or(|&n| separator(n));
                if boundary
                    && i > 0
                    && let Some(i) = self.lists.iter().position(|l| l.has_url(fnv.0))
                {
                    return Some(Hit(i));
                }
            }
        }
        None
    }

    /// The cache file: a magic line, then per list its strings and hash vectors.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.bytes() + 256 * self.lists.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.lists.len() as u32).to_le_bytes());
        for l in &self.lists {
            for s in [&l.source, &l.title, &l.updated] {
                let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
                out.extend_from_slice(&(b.len() as u16).to_le_bytes());
                out.extend_from_slice(b);
            }
            out.extend_from_slice(&l.fetched.to_le_bytes());
            out.extend_from_slice(&(l.hosts.len() as u32).to_le_bytes());
            out.extend_from_slice(&(l.urls.len() as u32).to_le_bytes());
            for h in l.hosts.iter().chain(&l.urls) {
                out.extend_from_slice(&h.to_le_bytes());
            }
        }
        out
    }

    /// Read a cache file; None when it is not one (or is cut short).
    pub fn decode(bytes: &[u8]) -> Option<Lists> {
        let mut r = Reader { bytes, at: 0 };
        if r.take(MAGIC.len())? != MAGIC {
            return None;
        }
        let n = r.u32()? as usize;
        let mut lists = Vec::with_capacity(n.min(64));
        for _ in 0..n {
            let mut strings = [String::new(), String::new(), String::new()];
            for s in &mut strings {
                let len = r.u16()? as usize;
                *s = String::from_utf8(r.take(len)?.to_vec()).ok()?;
            }
            let fetched = r.u64()?;
            let nh = r.u32()? as usize;
            let nu = r.u32()? as usize;
            if nh.checked_add(nu)?.checked_mul(8)? > r.bytes.len() - r.at {
                return None;
            }
            let mut read = |n: usize| -> Option<Vec<u64>> {
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(r.u64()?);
                }
                // Written sorted; a file that is not stays unusable rather than wrong.
                v.windows(2).all(|w| w[0] < w[1]).then_some(v)
            };
            let hosts = read(nh)?;
            let urls = read(nu)?;
            let [source, title, updated] = strings;
            lists.push(List {
                source,
                title,
                updated,
                fetched,
                hosts,
                urls,
            });
        }
        (r.at == bytes.len()).then_some(Lists { lists })
    }
}

const MAGIC: &[u8] = b"ermine-safety-lists 1\n";

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(s: &str) -> Entry {
        Entry::Host(s.into())
    }
    fn url(s: &str) -> Entry {
        Entry::Url(s.into())
    }

    #[test]
    fn line_formats() {
        // malware-filter's adblock syntax.
        assert_eq!(parse_line("||evil.example^"), vec![host("evil.example")]);
        assert_eq!(
            parse_line("||evil.example^$all"),
            vec![host("evil.example")]
        );
        assert_eq!(
            parse_line("||qrco.de/bgcKg6^$all"),
            vec![url("qrco.de/bgckg6")]
        );
        assert_eq!(
            parse_line("||docs.google.com/x/pub?start=false&amp;loop=fal"),
            vec![url("docs.google.com/x/pub?start=false&loop=fal")]
        );
        assert_eq!(
            parse_line("0-1-x.16215785.xyz"),
            vec![host("0-1-x.16215785.xyz")]
        );
        assert_eq!(parse_line("1.10.211.69"), vec![host("1.10.211.69")]);
        // Hosts files.
        assert_eq!(parse_line("0.0.0.0 bad.example"), vec![host("bad.example")]);
        assert_eq!(
            parse_line("127.0.0.1 a.example b.example # two"),
            vec![host("a.example"), host("b.example")]
        );
        assert_eq!(parse_line("127.0.0.1 localhost"), vec![]);
        assert_eq!(parse_line("0.0.0.0 0.0.0.0"), vec![]);
        // Plain URLs (OpenPhish's feed).
        assert_eq!(
            parse_line("https://Login.Evil.example/Path/x.php"),
            vec![url("login.evil.example/path/x.php")]
        );
        assert_eq!(
            parse_line("http://evil.example/"),
            vec![host("evil.example")]
        );
        // Skipped.
        for line in [
            "",
            "! Title: x",
            "# comment",
            "[Adblock Plus 2.0]",
            "@@||good.example^",
            "example.com##.ad",
            "||ads.*.example^",
            "some words here",
            "||^",
        ] {
            assert_eq!(parse_line(line), vec![], "{line:?}");
        }
    }

    const SAMPLE: &str = "! Title: Phishing URL Blocklist\n\
        ! Updated: 2026-11-03T12:02:40Z\n\
        ! Expires: 12 hours (update frequency)\n\
        evil.example\n\
        ||phish.weebly.example^$all\n\
        ||qrco.de/bgcKg6^$all\n\
        ||github.com/bad/repo/raw/x.zip^$all\n\
        ||acusense.ae/umbrella/^$all\n\
        ||0.gravatar.com/avatar/abc^$all\n";

    #[test]
    fn list_parsing_and_headers() {
        let l = parse("https://lists.example/phishing-filter.txt", SAMPLE, 7);
        assert_eq!(l.title, "Phishing URL Blocklist");
        assert_eq!(l.updated, "2026-11-03T12:02:40Z");
        assert_eq!(l.fetched, 7);
        assert_eq!((l.hosts(), l.urls()), (2, 4));
        let bare = parse(
            "https://lists.example/dir/urlhaus-filter-online.txt?x=1",
            "a.example\n",
            0,
        );
        assert_eq!(bare.title, "urlhaus-filter-online.txt");
        assert_eq!(bare.updated, "");
        let hosts = parse(
            "file:///h",
            "# Title: Hosts\n0.0.0.0 a.example\n0.0.0.0 a.example\n",
            0,
        );
        assert_eq!((hosts.title.as_str(), hosts.hosts()), ("Hosts", 1));
    }

    #[test]
    fn matching() {
        let lists = Lists::new(vec![
            parse("one", "||other.example^\n", 0),
            parse("two", SAMPLE, 0),
        ]);
        let hit = |u: &str| lists.url(u).map(|h| h.0);
        assert_eq!(hit("https://evil.example/"), Some(1));
        assert_eq!(hit("http://WWW.Evil.Example:8080/login"), Some(1));
        assert_eq!(hit("https://user@evil.example/"), Some(1));
        assert_eq!(hit("https://other.example/x"), Some(0));
        assert_eq!(hit("https://notevil.example/"), None);
        assert_eq!(hit("https://evil.example.com/"), None);
        // URL entries: the path up to a separator.
        assert_eq!(hit("https://qrco.de/bgcKg6"), Some(1));
        assert_eq!(hit("https://qrco.de/bgckg6?utm=1"), Some(1));
        assert_eq!(hit("https://qrco.de/bgckg6/more"), Some(1));
        assert_eq!(hit("https://qrco.de/bgckg67"), None);
        assert_eq!(hit("https://qrco.de/"), None);
        assert_eq!(hit("https://qrco.de/other"), None);
        assert_eq!(hit("https://github.com/bad/repo/raw/x.zip"), Some(1));
        assert_eq!(hit("https://github.com/bad/repo/raw/x.zip#frag"), Some(1));
        assert_eq!(hit("https://github.com/bad/repo"), None);
        assert_eq!(hit("https://github.com/"), None);
        assert_eq!(hit("https://www.github.com/bad/repo/raw/x.zip"), Some(1));
        assert_eq!(hit("https://acusense.ae/umbrella/"), Some(1));
        assert_eq!(hit("https://acusense.ae/umbrella/x"), None);
        assert_eq!(hit("https://0.gravatar.com/avatar/abc?s=96"), Some(1));
        assert_eq!(hit("ermine://start"), None);
        assert_eq!(hit("data:text/html,evil.example"), None);
        assert_eq!(lists.host("phish.weebly.example").map(|h| h.0), Some(1));
        assert_eq!(lists.host("a.phish.weebly.example").map(|h| h.0), Some(1));
        assert_eq!(lists.host("weebly.example"), None);
        assert_eq!(Lists::default().url("https://evil.example/"), None);
        // An IP address is matched whole, never by its "parents".
        let ips = Lists::new(vec![parse("ips", "2.3.4\n1.2.3.4\n", 0)]);
        assert!(ips.host("1.2.3.4").is_some());
        assert!(ips.host("9.2.3.4").is_none());
    }

    #[test]
    fn cache_round_trip() {
        let lists = Lists::new(vec![
            parse("https://a.example/one.txt", SAMPLE, 1_700_000_000),
            parse("https://a.example/two.txt", "0.0.0.0 b.example\n", 5),
        ]);
        let bytes = lists.encode();
        assert_eq!(Lists::decode(&bytes), Some(lists.clone()));
        assert_eq!(Lists::decode(&bytes[..bytes.len() - 1]), None);
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(Lists::decode(&longer), None);
        assert_eq!(Lists::decode(b"nonsense"), None);
        assert_eq!(
            Lists::decode(&Lists::default().encode()),
            Some(Lists::default())
        );
        assert!(Lists::default().is_empty());
        assert_eq!(lists.entries(), 7);
    }
}
