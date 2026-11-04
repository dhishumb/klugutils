//! Fingerprinting protection (`content.fingerprinting`): which level a page gets and the
//! site its noise is keyed on. The page side is `crates/ermine-app/src/js/farble.js`,
//! one script for every document of a tab; this module builds the table it reads.
//!
//! - The level (`off`, `standard`, `strict`) is decided by the *top-level* page, as Brave
//!   decides by the page in the address bar: a frame of another site gets its page's
//!   level. Patterns are matched on scheme, host and port only, since a cross-site frame
//!   knows its page's origin (`location.ancestorOrigins`) and not its path.
//! - The noise of a page is a function of a secret key and the page's *site*, so a site
//!   sees the same values in all its tabs and frames during a run and two sites see
//!   different ones. A site is approximately the registrable domain (eTLD+1), computed
//!   without the public-suffix list (8957 multi-label rules, 138 KB: too much to put
//!   in every document): the last two labels, three under a country code's common
//!   second-level names (`example.co.uk`) and under the hosting suffixes where
//!   unrelated sites are subdomains (`user.github.io`). Where the guess is wrong, one
//!   site's hosts get different keys (harmless) or two sites share one: sites under a
//!   public suffix the guess does not know, a hosting domain missing from
//!   [`PRIVATE_SUFFIXES`] or a rare registry (`city.kawasaki.jp`).
//! - The key is the shell's: new at every start, and one per private window.
//!
//! [`Plan`] is the table for the script; [`Plan::level_for`] answers the same question
//! as the script for `ermine://security`.

use crate::config::{Config, Value};
use std::fmt::Write as _;

pub const SETTING: &str = "content.fingerprinting";

/// How much a page's readable details are disguised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Off,
    Standard,
    Strict,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        Some(match s {
            "off" => Level::Off,
            "standard" => Level::Standard,
            "strict" => Level::Strict,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Standard => "standard",
            Level::Strict => "strict",
        }
    }

    /// The number the script compares with.
    fn code(self) -> u8 {
        self as u8
    }

    fn of(v: &Value) -> Level {
        v.as_str().and_then(Level::parse).unwrap_or(Level::Standard)
    }
}

/// Second-level names under which a country code's sites register (`co.uk`, `com.au`,
/// `ac.jp`, `gob.mx`): under a two-letter top-level domain, a host whose second label is
/// one of these has a three-label site.
pub const COUNTRY_SLDS: &[&str] = &[
    "ac", "asn", "bel", "biz", "co", "com", "ed", "edu", "firm", "gen", "go", "gob", "gov", "govt",
    "gr", "gv", "id", "ind", "info", "int", "k12", "lg", "ltd", "me", "mil", "mod", "muni", "ne",
    "net", "nhs", "nic", "nom", "or", "org", "plc", "police", "re", "res", "sch", "school", "web",
];

/// Public suffixes run by hosting services, under which every subdomain is a site of its
/// own (in the public-suffix list's private section): `alice.github.io` and
/// `bob.github.io` must not share a key.
pub const PRIVATE_SUFFIXES: &[&str] = &[
    "github.io",
    "gitlab.io",
    "blogspot.com",
    "herokuapp.com",
    "netlify.app",
    "vercel.app",
    "pages.dev",
    "workers.dev",
    "web.app",
    "firebaseapp.com",
    "appspot.com",
    "azurewebsites.net",
    "azurestaticapps.net",
    "cloudfront.net",
    "s3.amazonaws.com",
    "onrender.com",
    "fly.dev",
    "glitch.me",
    "ngrok.io",
    "ngrok-free.app",
    "codeberg.page",
    "neocities.org",
];

/// The site of `host` as the script computes it (see the module comment): an IP address,
/// `localhost` or another single-label name is its own site.
pub fn site(host: &str) -> String {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.contains(':')
        || !host.contains('.')
        || host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return host;
    }
    for suffix in PRIVATE_SUFFIXES {
        if let Some(rest) = host.strip_suffix(suffix)
            && let Some(rest) = rest.strip_suffix('.')
            && !rest.is_empty()
        {
            let label = rest.rsplit('.').next().unwrap_or(rest);
            return format!("{label}.{suffix}");
        }
    }
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let keep = if n >= 3 && labels[n - 1].len() == 2 && COUNTRY_SLDS.contains(&labels[n - 2]) {
        3
    } else {
        2
    };
    labels[n.saturating_sub(keep)..].join(".")
}

/// What a pattern says about a page's origin.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// None: any scheme.
    pub scheme: Option<String>,
    /// None: any host; Some((true, d)): `d` and its subdomains; Some((false, h)): `h`.
    pub host: Option<(bool, String)>,
    pub port: Option<u16>,
    pub level: Level,
}

impl Rule {
    fn matches(&self, scheme: &str, host: &str, port: Option<u16>) -> bool {
        if self.scheme.as_deref().is_some_and(|s| s != scheme) {
            return false;
        }
        let host_ok = match &self.host {
            None => true,
            Some((false, h)) => host == h,
            Some((true, d)) => {
                host == d
                    || host
                        .strip_suffix(d.as_str())
                        .is_some_and(|r| r.ends_with('.'))
            }
        };
        host_ok && self.port.is_none_or(|p| Some(p) == port)
    }
}

/// The levels for every page: the global one and the per-site patterns, in the order
/// they are tried (the first match wins: `:set -t` before `:set` before config.toml,
/// later patterns before earlier ones, as `Config::get_for` reads them).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub default: Level,
    pub rules: Vec<Rule>,
}

impl Plan {
    pub fn from_config(config: &Config) -> Plan {
        let rules = config
            .pattern_rules(SETTING)
            .into_iter()
            .map(|(pat, v)| {
                let (scheme, host, port) = pat.origin_parts();
                Rule {
                    scheme: scheme.map(str::to_string),
                    host: host.map(|(sub, h)| (sub, h.to_string())),
                    port,
                    level: Level::of(&v),
                }
            })
            .collect();
        Plan {
            default: Level::of(&config.get(SETTING)),
            rules,
        }
    }

    /// Whether any page can get a level other than off (else no script is installed).
    pub fn any_on(&self) -> bool {
        self.default != Level::Off || self.rules.iter().any(|r| r.level != Level::Off)
    }

    /// The level of a top-level page at `url` (the script's rule).
    pub fn level_for(&self, url: &str) -> Level {
        let Ok(u) = url::Url::parse(url) else {
            return self.default;
        };
        let host = u
            .host_str()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_lowercase();
        let port = u.port_or_known_default();
        self.rules
            .iter()
            .find(|r| r.matches(u.scheme(), &host, port))
            .map_or(self.default, |r| r.level)
    }

    /// The script's configuration, a JavaScript object literal: the key as four 32-bit
    /// words, the levels and the site rules' lists.
    pub fn script_config(&self, key: [u32; 4]) -> String {
        let mut out = format!(
            "{{k:[{},{},{},{}],d:{},r:[",
            key[0],
            key[1],
            key[2],
            key[3],
            self.default.code()
        );
        for (i, r) in self.rules.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let (kind, host) = match &r.host {
                None => (0, ""),
                Some((false, h)) => (1, h.as_str()),
                Some((true, d)) => (2, d.as_str()),
            };
            let _ = write!(
                out,
                "[{},{kind},{},{},{}]",
                js_str(r.scheme.as_deref().unwrap_or("")),
                js_str(host),
                r.port.unwrap_or(0),
                r.level.code()
            );
        }
        let _ = write!(
            out,
            "],s:{},p:{}}}",
            js_str(&COUNTRY_SLDS.join(" ")),
            js_str(&PRIVATE_SUFFIXES.join(" "))
        );
        out
    }
}

/// Whether a page's script skips it: Ermine's and Chromium's own pages (`farble.js`
/// returns at once there).
pub fn exempt(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or("");
    matches!(
        scheme,
        "ermine" | "qute" | "chrome" | "chrome-extension" | "chrome-untrusted" | "devtools"
    )
}

/// What `ermine://security` says for a page at `url`: the level its document got from
/// the script installed when it loaded (`doc`, None: no script), and the level a reload
/// would give it under the current configuration when that differs.
pub fn applied(doc: Option<&Plan>, now: &Plan, url: &str) -> String {
    if exempt(url) {
        return "not applied (Ermine's own page)".into();
    }
    let had = doc.map_or(Level::Off, |p| p.level_for(url));
    let will = now.level_for(url);
    let mut out = match had {
        Level::Off => "off".to_string(),
        l => format!("{}, applied", l.name()),
    };
    if will != had {
        let _ = write!(out, " ({} after a reload)", will.name());
    }
    out
}

/// A JavaScript string literal (JSON's escaping, plus `<` so the text can never close a
/// script element).
fn js_str(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_default()
        .replace('<', "\\u003c")
}

/// The key words from 32 hex digits (the shell's random token); a shorter or invalid
/// string gives zeros where it ends.
pub fn key_from_hex(hex: &str) -> [u32; 4] {
    let mut key = [0u32; 4];
    for (i, k) in key.iter_mut().enumerate() {
        *k = hex
            .get(i * 8..i * 8 + 8)
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .unwrap_or(0);
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Scope;

    #[test]
    fn sites_group_subdomains() {
        assert_eq!(site("a.example.com"), "example.com");
        assert_eq!(site("b.example.com"), site("a.example.com"));
        assert_eq!(site("example.com"), "example.com");
        assert_eq!(site("WWW.Example.COM."), "example.com");
        assert_eq!(site("news.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(site("www.abc.net.au"), "abc.net.au");
        assert_eq!(site("www.mext.go.jp"), "mext.go.jp");
        // A two-letter TLD alone is no reason for three labels.
        assert_eq!(site("www.example.de"), "example.de");
        assert_eq!(site("a.b.example.io"), "example.io");
        // Hosting suffixes: each subdomain is its own site.
        assert_eq!(site("alice.github.io"), "alice.github.io");
        assert_eq!(site("docs.alice.github.io"), "alice.github.io");
        assert_ne!(site("alice.github.io"), site("bob.github.io"));
        assert_eq!(site("github.io"), "github.io");
        assert_eq!(site("bucket.s3.amazonaws.com"), "bucket.s3.amazonaws.com");
        // Addresses and single labels are their own sites.
        assert_eq!(site("127.0.0.1"), "127.0.0.1");
        assert_eq!(site("localhost"), "localhost");
        assert_eq!(site("[::1]"), "[::1]");
        assert_eq!(site(""), "");
        assert_ne!(site("127.0.0.1"), site("localhost"));
    }

    fn plan(toml: &str) -> Plan {
        let mut c = Config::new();
        assert_eq!(c.load_toml(toml, Scope::File), Ok(vec![]));
        Plan::from_config(&c)
    }

    #[test]
    fn default_is_standard() {
        let p = plan("");
        assert_eq!(p.default, Level::Standard);
        assert!(p.rules.is_empty());
        assert!(p.any_on());
        assert_eq!(p.level_for("https://example.com/"), Level::Standard);
        assert!(!plan("\"content.fingerprinting\" = \"off\"").any_on());
    }

    #[test]
    fn values_are_validated() {
        let mut c = Config::new();
        let warnings = c
            .load_toml("\"content.fingerprinting\" = \"paranoid\"", Scope::File)
            .unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(Plan::from_config(&c).default, Level::Standard);
        for v in ["off", "standard", "strict"] {
            let mut c = Config::new();
            let toml = format!("\"content.fingerprinting\" = \"{v}\"");
            assert_eq!(c.load_toml(&toml, Scope::File), Ok(vec![]));
            assert_eq!(Plan::from_config(&c).default.name(), v);
        }
    }

    #[test]
    fn patterns_decide_per_site() {
        let p = plan(
            "\"content.fingerprinting\" = \"strict\"\n\
             [[pattern]]\nmatch = \"*://*.example.com/*\"\n\"content.fingerprinting\" = \"off\"\n\
             [[pattern]]\nmatch = \"https://maps.example.com/app/*\"\n\"content.fingerprinting\" = \"standard\"\n\
             [[pattern]]\nmatch = \"http://localhost:8080/*\"\n\"content.fingerprinting\" = \"off\"\n",
        );
        assert_eq!(p.default, Level::Strict);
        assert_eq!(p.level_for("https://example.com/"), Level::Off);
        assert_eq!(p.level_for("http://a.example.com/x"), Level::Off);
        // The later pattern wins, path or not (paths are not looked at).
        assert_eq!(p.level_for("https://maps.example.com/"), Level::Standard);
        assert_eq!(p.level_for("http://maps.example.com/"), Level::Off);
        assert_eq!(p.level_for("https://notexample.com/"), Level::Strict);
        assert_eq!(p.level_for("http://localhost:8080/a"), Level::Off);
        assert_eq!(p.level_for("http://localhost:8081/a"), Level::Strict);
        assert_eq!(p.level_for("not a url"), Level::Strict);
        // :set -t beats config.toml.
        let mut c = Config::new();
        c.load_toml(
            "[[pattern]]\nmatch = \"*://localhost/*\"\n\"content.fingerprinting\" = \"off\"\n",
            Scope::File,
        )
        .unwrap();
        let pat = crate::urlmatch::UrlPattern::parse("*://*/*").unwrap();
        c.set(
            SETTING,
            Value::Str("strict".into()),
            Some(&pat),
            Scope::Temp,
        )
        .unwrap();
        assert_eq!(
            Plan::from_config(&c).level_for("http://localhost/"),
            Level::Strict
        );
    }

    #[test]
    fn script_config_is_a_literal() {
        let p = plan(
            "[[pattern]]\nmatch = \"*://*.example.com/*\"\n\"content.fingerprinting\" = \"off\"\n\
             [[pattern]]\nmatch = \"https://a.test:8443/*\"\n\"content.fingerprinting\" = \"strict\"\n",
        );
        let js = p.script_config([1, 2, 0xffff_ffff, 4]);
        assert!(
            js.starts_with(
                "{k:[1,2,4294967295,4],d:1,r:[[\"https\",1,\"a.test\",8443,2],[\"\",2,\"example.com\",0,0]],s:\"ac "
            ),
            "{js}"
        );
        assert!(js.ends_with(" neocities.org\"}"), "{js}");
        assert_eq!(js_str("</script>"), "\"\\u003c/script>\"");
    }

    #[test]
    fn applied_says_what_the_document_got() {
        let std = plan("");
        let off = plan("\"content.fingerprinting\" = \"off\"");
        let url = "https://example.com/";
        assert_eq!(applied(Some(&std), &std, url), "standard, applied");
        assert_eq!(applied(None, &std, url), "off (standard after a reload)");
        assert_eq!(
            applied(Some(&std), &off, url),
            "standard, applied (off after a reload)"
        );
        assert_eq!(applied(None, &off, url), "off");
        assert_eq!(
            applied(Some(&std), &std, "ermine://security"),
            "not applied (Ermine's own page)"
        );
        assert!(!exempt("about:blank") && !exempt("file:///x.html") && exempt("chrome://gpu"));
    }

    #[test]
    fn keys_from_hex() {
        assert_eq!(
            key_from_hex("0000000100000002ffffffff0000000a"),
            [1, 2, 0xffff_ffff, 10]
        );
        assert_eq!(key_from_hex("zz"), [0; 4]);
    }
}
