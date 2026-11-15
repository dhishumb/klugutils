//! Request blocking: qutebrowser's host blocker (`content.blocking.hosts.*`) and Brave's
//! adblock engine (`content.blocking.adblock.*`, via the `adblock` crate). The decision runs
//! on CEF's IO thread in `on_before_resource_load`, so the state is a global behind a lock;
//! the shell pushes the configuration in and `:adblock-update` rebuilds the lists.

use ermine_core::urlmatch::UrlPattern;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Hosts,
    Adblock,
    Both,
}

impl Method {
    pub fn parse(s: &str) -> Self {
        match s {
            "hosts" => Method::Hosts,
            "adblock" => Method::Adblock,
            _ => Method::Both, // "auto" and "both": the adblock engine is always built in
        }
    }
}

#[derive(Default)]
pub struct Config {
    pub enabled: bool,
    pub method: Option<Method>,
    pub block_subdomains: bool,
    pub whitelist: Vec<UrlPattern>,
}

#[derive(Default)]
struct State {
    config: Config,
    hosts: Hosts,
    engine: Option<adblock::Engine>,
}

/// The blocked hostnames, sorted and packed into one string, found by binary search.
/// StevenBlack's list (77,000 hosts) takes 1.8 MiB of the browser process this way, 5.1 MiB
/// as a `HashSet<String>`.
#[derive(Default)]
pub struct Hosts {
    text: String,
    /// Where each host starts in `text`, plus the end.
    starts: Vec<u32>,
}

impl Hosts {
    pub fn new(mut hosts: Vec<String>) -> Self {
        hosts.sort_unstable();
        hosts.dedup();
        let mut text = String::with_capacity(hosts.iter().map(String::len).sum());
        let mut starts = Vec::with_capacity(hosts.len() + 1);
        for h in &hosts {
            starts.push(text.len() as u32);
            text.push_str(h);
        }
        starts.push(text.len() as u32);
        Self { text, starts }
    }

    pub fn len(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    fn get(&self, i: usize) -> &str {
        &self.text[self.starts[i] as usize..self.starts[i + 1] as usize]
    }

    pub fn contains(&self, host: &str) -> bool {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.get(mid).cmp(host) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
    }
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(|| RwLock::new(State::default()));

pub fn configure(config: Config) {
    if let Ok(mut s) = STATE.write() {
        s.config = config;
    }
}

pub fn enabled() -> bool {
    STATE.read().map(|s| s.config.enabled).unwrap_or(false)
}

/// Counts of what is loaded: (hosts, adblock engine present).
#[allow(dead_code)]
pub fn status() -> (usize, bool) {
    STATE
        .read()
        .map(|s| (s.hosts.len(), s.engine.is_some()))
        .unwrap_or((0, false))
}

fn hosts_cache() -> PathBuf {
    crate::ermine_dir().join("blocked-hosts")
}

fn adblock_cache() -> PathBuf {
    crate::ermine_dir().join("adblock-cache.dat")
}

/// Hostnames to look up for `host`: itself, then each parent domain of two labels or more
/// when `content.blocking.hosts.block_subdomains` (qutebrowser's `blockutils.hostnames`).
fn hostnames(host: &str, subdomains: bool) -> impl Iterator<Item = &str> {
    let parents = host
        .match_indices('.')
        .map(move |(i, _)| &host[i + 1..])
        .filter(|rest| rest.contains('.'));
    std::iter::once(host).chain(parents.take_while(move |_| subdomains))
}

/// Map CEF's resource type to the adblock engine's request type.
pub fn request_type(rt: cef::ResourceType) -> &'static str {
    use cef::ResourceType as T;
    if rt == T::MAIN_FRAME {
        "document"
    } else if rt == T::SUB_FRAME {
        "subdocument"
    } else if rt == T::STYLESHEET {
        "stylesheet"
    } else if rt == T::SCRIPT {
        "script"
    } else if rt == T::IMAGE || rt == T::FAVICON {
        "image"
    } else if rt == T::FONT_RESOURCE {
        "font"
    } else if rt == T::OBJECT || rt == T::PLUGIN_RESOURCE {
        "object"
    } else if rt == T::MEDIA {
        "media"
    } else if rt == T::XHR {
        "xmlhttprequest"
    } else if rt == T::PING || rt == T::CSP_REPORT {
        "ping"
    } else {
        "other"
    }
}

/// Should `url`, requested by the page at `first_party`, be blocked? Any thread.
pub fn should_block(url: &str, first_party: &str, request_type: &str) -> bool {
    let Ok(s) = STATE.read() else { return false };
    if !s.config.enabled {
        return false;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return false;
    }
    if s.config.whitelist.iter().any(|p| p.matches_str(url)) {
        return false;
    }
    let method = s.config.method.unwrap_or(Method::Both);
    if matches!(method, Method::Hosts | Method::Both)
        && let Some(host) = parsed.host_str()
        && hostnames(host, s.config.block_subdomains).any(|h| s.hosts.contains(h))
    {
        return true;
    }
    if matches!(method, Method::Adblock | Method::Both)
        && let Some(engine) = &s.engine
        && let Ok(req) = adblock::request::Request::new(url, first_party, request_type, "GET")
    {
        return engine.check_network_request(&req).should_block();
    }
    false
}

/// qutebrowser's hosts parsing: `ip host [aliases]` or bare hosts, `#` comments, with the
/// loopback names dropped.
pub fn parse_hosts(text: &str) -> HashSet<String> {
    const SKIP: [&str; 12] = [
        "localhost",
        "localhost.localdomain",
        "local",
        "broadcasthost",
        "ip6-localhost",
        "ip6-loopback",
        "ip6-localnet",
        "ip6-mcastprefix",
        "ip6-allnodes",
        "ip6-allrouters",
        "ip6-allhosts",
        "0.0.0.0",
    ];
    let mut out = HashSet::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        let hosts: &[&str] = if parts.len() == 1 {
            &parts
        } else {
            &parts[1..]
        };
        for host in hosts {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            if host.is_empty() || SKIP.contains(&host.as_str()) {
                continue;
            }
            out.insert(host);
        }
    }
    out
}

/// Load the caches written by the last `:adblock-update` (worker thread; reports back),
/// then run `after` on the same thread (the phishing lists' cache, `crate::safety`).
pub fn load_caches(
    report: impl FnOnce(Result<(usize, bool), String>) + Send + 'static,
    after: impl FnOnce() + Send + 'static,
) {
    std::thread::Builder::new()
        .name("adblock-load".into())
        .spawn(move || {
            let hosts = std::fs::read_to_string(hosts_cache())
                .map(|t| {
                    Hosts::new(
                        t.lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(str::to_string)
                            .collect(),
                    )
                })
                .unwrap_or_default();
            let engine = std::fs::read(adblock_cache()).ok().and_then(|bytes| {
                let mut engine = adblock::Engine::default();
                match engine.deserialize(&bytes) {
                    Ok(()) => Some(engine),
                    Err(e) => {
                        tracing::warn!("adblock cache unreadable: {e:?}");
                        None
                    }
                }
            });
            let result = (hosts.len(), engine.is_some());
            if let Ok(mut s) = STATE.write() {
                s.hosts = hosts;
                s.engine = engine;
            }
            report(Ok(result));
            after();
        })
        .ok();
}

/// Build the block state from downloaded list texts (worker thread), write the caches and
/// report `(hosts, adblock lists used)`.
pub fn rebuild(
    host_lists: Vec<String>,
    adblock_lists: Vec<String>,
    report: impl FnOnce(Result<(usize, usize), String>) + Send + 'static,
) {
    std::thread::Builder::new()
        .name("adblock-build".into())
        .spawn(move || {
            let mut hosts = HashSet::new();
            for text in &host_lists {
                hosts.extend(parse_hosts(text));
            }
            let engine = if adblock_lists.is_empty() {
                None
            } else {
                let mut set = adblock::lists::FilterSet::new(false);
                for text in &adblock_lists {
                    set.add_filter_list(text.clone(), adblock::lists::ParseOptions::default());
                }
                Some(adblock::Engine::new_with_filter_set(set))
            };
            let hosts = Hosts::new(hosts.into_iter().collect());
            let text = (0..hosts.len())
                .map(|i| hosts.get(i))
                .collect::<Vec<_>>()
                .join("\n");
            if let Err(e) = std::fs::write(hosts_cache(), text) {
                return report(Err(format!("writing {}: {e}", hosts_cache().display())));
            }
            match &engine {
                Some(engine) => {
                    let bytes = engine.serialize();
                    if let Err(e) = std::fs::write(adblock_cache(), bytes) {
                        return report(Err(format!("writing {}: {e}", adblock_cache().display())));
                    }
                }
                None => {
                    let _ = std::fs::remove_file(adblock_cache());
                }
            }
            let n = hosts.len();
            if let Ok(mut s) = STATE.write() {
                s.hosts = hosts;
                s.engine = engine;
            }
            report(Ok((n, adblock_lists.len())));
        })
        .ok();
}

/// Shared accumulator for the list downloads of one `:adblock-update`.
pub struct Update {
    pub host_texts: Vec<String>,
    pub adblock_texts: Vec<String>,
    pub errors: Vec<String>,
    pub remaining: usize,
}

pub type SharedUpdate = Arc<std::sync::Mutex<Update>>;

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that set the global `STATE` take turns.
    static STATE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn hosts_parsing() {
        let hosts = parse_hosts(
            "# comment\n127.0.0.1 localhost\n0.0.0.0 ads.example.com # trailing\n\
             0.0.0.0 a.tracker.net b.tracker.net\nbare.example.org\n::1 ip6-localhost\n",
        );
        assert!(hosts.contains("ads.example.com"));
        assert!(hosts.contains("a.tracker.net"));
        assert!(hosts.contains("b.tracker.net"));
        assert!(hosts.contains("bare.example.org"));
        assert!(!hosts.contains("localhost"));
        assert!(!hosts.contains("ip6-localhost"));
        assert_eq!(hosts.len(), 4);
    }

    /// The cost of one decision with real lists (docs/PERFORMANCE.md):
    /// `ERMINE_BENCH_LISTS=DIR cargo test --release -p ermine-app should_block_cost --
    /// --ignored --nocapture`, DIR holding the caches `:adblock-update` wrote.
    #[test]
    #[ignore]
    fn should_block_cost() {
        let _state = STATE_TESTS.lock().unwrap();
        let dir = PathBuf::from(std::env::var("ERMINE_BENCH_LISTS").unwrap());
        let text = std::fs::read_to_string(dir.join("blocked-hosts")).unwrap();
        let mut engine = adblock::Engine::default();
        engine
            .deserialize(&std::fs::read(dir.join("adblock-cache.dat")).unwrap())
            .unwrap();
        {
            let mut s = STATE.write().unwrap();
            s.config = Config {
                enabled: true,
                method: Some(Method::Both),
                block_subdomains: true,
                whitelist: vec![],
            };
            s.hosts = Hosts::new(text.lines().map(str::to_string).collect());
            s.engine = Some(engine);
        }
        let urls: Vec<String> = (0..2000)
            .map(|i| format!("https://cdn{}.example.org/assets/{i}.png?v={i}", i % 7))
            .collect();
        let t = std::time::Instant::now();
        let blocked = urls
            .iter()
            .filter(|u| should_block(u, "https://www.example.org/", "image"))
            .count();
        eprintln!(
            "should_block: {:?} per request ({blocked} of {} blocked)",
            t.elapsed() / urls.len() as u32,
            urls.len()
        );
        assert!(should_block(
            "https://cdn.example.org/prebid.js",
            "https://www.example.org/",
            "script"
        ));
    }

    #[test]
    fn hostname_chain() {
        let names = |h, sub| hostnames(h, sub).collect::<Vec<_>>();
        assert_eq!(
            names("a.b.example.com", true),
            vec!["a.b.example.com", "b.example.com", "example.com"]
        );
        assert_eq!(names("a.b.example.com", false), vec!["a.b.example.com"]);
        assert_eq!(names("localhost", true), vec!["localhost"]);
    }

    #[test]
    fn packed_hosts() {
        let hosts = Hosts::new(
            ["b.example", "a.example", "c.example", "a.example"]
                .map(String::from)
                .to_vec(),
        );
        assert_eq!(hosts.len(), 3);
        for h in ["a.example", "b.example", "c.example"] {
            assert!(hosts.contains(h), "{h}");
        }
        for h in ["", "a", "a.exampl", "a.examplee", "d.example", "example"] {
            assert!(!hosts.contains(h), "{h}");
        }
        assert!(!Hosts::default().contains("a.example"));
    }

    #[test]
    fn blocking_decisions() {
        let _state = STATE_TESTS.lock().unwrap();
        {
            let mut s = STATE.write().unwrap();
            s.config = Config {
                enabled: true,
                method: Some(Method::Hosts),
                block_subdomains: true,
                whitelist: vec![UrlPattern::parse("*://ok.ads.example.com/*").unwrap()],
            };
            s.hosts = Hosts::new(vec!["ads.example.com".to_string()]);
        }
        assert!(should_block(
            "https://ads.example.com/x.js",
            "https://site/",
            "script"
        ));
        assert!(should_block(
            "https://cdn.ads.example.com/x.js",
            "https://site/",
            "script"
        ));
        assert!(!should_block(
            "https://ok.ads.example.com/x.js",
            "https://site/",
            "script"
        ));
        assert!(!should_block(
            "https://example.com/",
            "https://site/",
            "document"
        ));
        assert!(!should_block(
            "data:text/plain,hi",
            "https://site/",
            "other"
        ));
        STATE.write().unwrap().config.enabled = false;
        assert!(!should_block(
            "https://ads.example.com/x.js",
            "https://site/",
            "script"
        ));
    }
}
