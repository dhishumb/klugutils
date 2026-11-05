//! Per-site settings that are Chromium content settings, applied on the next navigation
//! or reload instead of when a tab's browser is created (`BrowserSettings` is fixed for a
//! browser's life, so a `:set -u PATTERN content.javascript.enabled false` used to need a
//! new tab). The mechanism is `content.javascript.jit`'s (`hardening.rs`): the global value
//! is the request context's default for the content type, and before every navigation
//! (`on_before_browse`, UI thread, so the write is in place when the document commits)
//! the URL's origin gets an exception when its pattern value differs, none otherwise.
//! Private windows' in-memory contexts get the value written every time, since they do
//! not share the global context's defaults.
//!
//! The same module keeps the Chromium preferences behind `content.headers.do_not_track`
//! and third-party cookies in step, set at runtime on the global request context. (Not
//! `intl.accept_languages`: CEF rewrites it from `accept_language_list`, so
//! `content.headers.accept_language` is a startup setting, `early.rs`.)
//!
//! Third-party cookies per site (`[[pattern]]` with `content.cookies.accept = "all"`
//! while the global value blocks them) are cookie exceptions keyed on the *top-level*
//! site, `*,SITE` (what Chrome's "Allowed to use third-party cookies" list writes;
//! Chromium lets a third party's cookies through when the matching exception's patterns
//! are not both wildcards, `CookieSettingsBase::DecideAccess`). CEF's
//! `set_content_setting` cannot write one: for cookies it scopes the exception to the
//! requesting origin with a wildcard top level
//! (`HostContentSettingsMap::SetContentSettingDefaultScope`) and does nothing without a
//! requesting URL. So `write_third_party` writes those entries into the exceptions
//! preference itself, which Chromium's pref provider rereads when it changes: once per
//! config change, nothing per navigation.

use cef::{
    CefString, ContentSettingTypes, ContentSettingValues, ImplDictionaryValue, ImplListValue,
    ImplPreferenceManager, ImplRequestContext, ImplValue, RequestContext,
};
use ermine_core::config::{Config, Value};
use std::sync::{Mutex, RwLock};

/// A setting that maps onto a content type, and whether a value allows it.
struct Mapped {
    setting: &'static str,
    ty: ContentSettingTypes,
    allow: fn(&Value) -> bool,
}

fn truthy(v: &Value) -> bool {
    v.as_bool().unwrap_or(true)
}

/// `content.cookies.accept`: only `never` refuses a site's own cookies; the third-party
/// values are the global preference (`third_party_cookies`).
fn cookies_allowed(v: &Value) -> bool {
    v.as_str() != Some("never")
}

const MAPPED: &[Mapped] = &[
    Mapped {
        setting: "content.javascript.enabled",
        ty: ContentSettingTypes::JAVASCRIPT,
        allow: truthy,
    },
    Mapped {
        setting: "content.images",
        ty: ContentSettingTypes::IMAGES,
        allow: truthy,
    },
    Mapped {
        setting: "content.cookies.accept",
        ty: ContentSettingTypes::COOKIES,
        allow: cookies_allowed,
    },
];

/// The config `navigation` reads: `on_before_browse` can run while the shell is borrowed
/// (a browser created synchronously starts navigating), so it keeps a copy.
static CONFIG: RwLock<Option<Config>> = RwLock::new(None);
/// What was last written to the global context, per `MAPPED` entry and preference; empty
/// until CEF runs.
static WRITTEN: Mutex<Option<Written>> = Mutex::new(None);

#[derive(Default, PartialEq)]
struct Written {
    defaults: Vec<bool>,
    prefs: Vec<(&'static str, Pref)>,
    /// The top-level sites (content settings patterns) whose pages may embed
    /// third-party cookies.
    third_party: Vec<String>,
}

/// A Chromium profile preference's value; `Default` restores Chromium's own.
#[derive(Clone, Debug, PartialEq)]
enum Pref {
    Bool(bool),
    Int(i32),
    Str(String),
    List(Vec<String>),
    /// An empty dictionary (clears a dictionary preference).
    EmptyDict,
    Default,
}

/// `fonts.web.family.*` and the common-script (`Zyyy`) font preferences behind them.
const FONT_FAMILIES: &[(&str, &str)] = &[
    (
        "fonts.web.family.standard",
        "webkit.webprefs.fonts.standard.Zyyy",
    ),
    ("fonts.web.family.fixed", "webkit.webprefs.fonts.fixed.Zyyy"),
    ("fonts.web.family.serif", "webkit.webprefs.fonts.serif.Zyyy"),
    (
        "fonts.web.family.sans_serif",
        "webkit.webprefs.fonts.sansserif.Zyyy",
    ),
    (
        "fonts.web.family.cursive",
        "webkit.webprefs.fonts.cursive.Zyyy",
    ),
    (
        "fonts.web.family.fantasy",
        "webkit.webprefs.fonts.fantasy.Zyyy",
    ),
];

/// `fonts.web.size.*` (CSS pixels) and their preferences.
const FONT_SIZES: &[(&str, &str)] = &[
    (
        "fonts.web.size.default",
        "webkit.webprefs.default_font_size",
    ),
    (
        "fonts.web.size.default_fixed",
        "webkit.webprefs.default_fixed_font_size",
    ),
    (
        "fonts.web.size.minimum",
        "webkit.webprefs.minimum_font_size",
    ),
    (
        "fonts.web.size.minimum_logical",
        "webkit.webprefs.minimum_logical_font_size",
    ),
];

/// The config changed (or was loaded): keep a copy and, once CEF runs, the defaults.
pub fn sync(config: &Config) {
    if let Ok(mut g) = CONFIG.write() {
        *g = Some(config.clone());
    }
    let ready = WRITTEN.lock().is_ok_and(|w| w.is_some());
    if ready {
        write_globals(config);
    }
}

/// CEF is up: write the defaults and preferences for the first time.
pub fn ready() {
    if let Ok(mut w) = WRITTEN.lock() {
        w.get_or_insert_with(Written::default);
    }
    let config = CONFIG.read().ok().and_then(|g| g.clone());
    if let Some(config) = config {
        write_globals(&config);
    }
}

/// `content.headers.accept_language` as CEF's `accept_language_list`: the language list
/// without the `q` weights, which Chromium adds itself.
pub fn accept_languages(header: &str) -> String {
    header
        .split(',')
        .map(|l| l.split(';').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

/// The preferences Ermine keeps in step with its settings. Fonts and the default encoding
/// are preferences rather than `BrowserSettings`, which Chrome-bootstrapped CEF ignores for
/// fonts (verified 1.4: `minimum_font_size` and `default_font_size` had no effect); as
/// preferences they also apply to open tabs at once. Global values only.
/// Chromium profile preferences Ermine always sets, so nothing of a page is sent to a
/// Google service:
/// - `safebrowsing.enabled`, `safebrowsing.enhanced`: Chromium's Safe Browsing (URL
///   lookups, list updates, download pings); Ermine's own `content.safety` checks pages
///   on the computer;
/// - `net.network_prediction_options` = 2 (never): DNS prefetch and preconnects to the
///   links of a page and the search engine;
/// - `search.suggest_enabled`, `alternate_error_pages.enabled`: search suggestions and the
///   "did you mean" lookups of an error page (Ermine has neither UI);
/// - `spellcheck.use_spelling_service`: Google's online spelling service;
/// - `url_keyed_anonymized_data_collection.enabled`: "make searches and browsing better";
/// - `translate.enabled`, `media_router.enable_media_router`: translate, casting;
/// - `credentials_enable_service`, `autofill.profile_enabled`,
///   `autofill.credit_card_enabled`: Chromium's password manager and autofill (Ermine
///   saves logins itself, `passwords.*`).
const QUIET_PREFS: &[(&str, Pref)] = &[
    ("safebrowsing.enabled", Pref::Bool(false)),
    ("safebrowsing.enhanced", Pref::Bool(false)),
    ("net.network_prediction_options", Pref::Int(2)),
    ("search.suggest_enabled", Pref::Bool(false)),
    ("alternate_error_pages.enabled", Pref::Bool(false)),
    ("spellcheck.use_spelling_service", Pref::Bool(false)),
    (
        "url_keyed_anonymized_data_collection.enabled",
        Pref::Bool(false),
    ),
    ("translate.enabled", Pref::Bool(false)),
    ("media_router.enable_media_router", Pref::Bool(false)),
    ("credentials_enable_service", Pref::Bool(false)),
    ("autofill.profile_enabled", Pref::Bool(false)),
    ("autofill.credit_card_enabled", Pref::Bool(false)),
];

fn prefs(config: &Config) -> Vec<(&'static str, Pref)> {
    let mut out = vec![
        (
            "enable_do_not_track",
            Pref::Bool(config.get_bool("content.headers.do_not_track")),
        ),
        // Chromium's `CookieControlsMode`: 0 off, 1 block third-party cookies.
        (
            "profile.cookie_controls_mode",
            Pref::Int(blocks_third_party(&config.get("content.cookies.accept")) as i32),
        ),
        // Chromium keeps a history of its own (`cache/cef/default/History`, plain SQLite)
        // that Ermine never reads: its own is in the encrypted store. Off, so visits are
        // recorded there only (`store::forget_chromium_history` removes what 1.x left).
        ("history.saving_disabled", Pref::Bool(true)),
    ];
    for (setting, pref) in FONT_FAMILIES {
        out.push((
            pref,
            match config.get(setting) {
                Value::Str(f) if !f.is_empty() => Pref::Str(f),
                _ => Pref::Default,
            },
        ));
    }
    for (setting, pref) in FONT_SIZES {
        out.push((
            pref,
            match config.get(setting).as_int() {
                Some(n) => Pref::Int(n.clamp(0, 1000) as i32),
                None => Pref::Default,
            },
        ));
    }
    out.push((
        "intl.charset_default",
        match config.get_string("content.default_encoding") {
            e if e.is_empty() => Pref::Default,
            e => Pref::Str(e),
        },
    ));
    // Chromium's services that would send pages, typing or forms to Google, off whatever
    // a Chrome profile would default to (the switches in `early::QUIET_SWITCHES` stop
    // what runs before these are read; docs/SECURITY.md lists both).
    out.extend(QUIET_PREFS.iter().map(|(name, pref)| (*name, pref.clone())));
    // content.https_upgrade: Chromium's HTTPS-Upgrades (`upgrade.rs`). Its enterprise
    // policy preferences are the switches: off everywhere, and the hosts never upgraded
    // (content settings patterns, as `third_party_sites`).
    out.push((
        "https_upgrades.policy.upgrades_enabled",
        match config.get_bool("content.https_upgrade") {
            true => Pref::Default,
            false => Pref::Bool(false),
        },
    ));
    let http_sites: Vec<String> = config
        .pattern_values("content.https_upgrade")
        .into_iter()
        .filter(|(_, v)| v.as_bool() == Some(false))
        .filter_map(|(p, _)| p.content_settings_pattern())
        .collect();
    out.push((
        "https_upgrades.policy.http_allowlist",
        match http_sites.is_empty() {
            true => Pref::Default,
            false => Pref::List(http_sites),
        },
    ));
    // The hosts that fell back to http, which Chromium keeps for 15 days: emptied once
    // per run (written when it differs from the last write, so at startup), so a host is
    // tried over https again after a restart.
    out.push((
        "profile.content_settings.exceptions.http_allowed",
        Pref::EmptyDict,
    ));
    out
}

/// `content.cookies.accept` values that block third-party cookies.
fn blocks_third_party(v: &Value) -> bool {
    matches!(v.as_str(), Some("no-3rdparty" | "no-unknown-3rdparty"))
}

/// The top-level sites whose pages get third-party cookies: the patterns that set
/// `content.cookies.accept` to `all` while the global value blocks them, as content
/// settings patterns (no paths).
fn third_party_sites(config: &Config) -> Vec<String> {
    let name = "content.cookies.accept";
    if !blocks_third_party(&config.get(name)) {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for (pattern, value) in config.pattern_values(name) {
        if value.as_str() == Some("all")
            && let Some(site) = pattern.content_settings_pattern()
            && !out.contains(&site)
        {
            out.push(site);
        }
    }
    out
}

/// Chromium's cookie exceptions preference: `"PRIMARY,SECONDARY": {"setting": N, ...}`.
const COOKIE_EXCEPTIONS: &str = "profile.content_settings.exceptions.cookies";

/// Replace the `*,SITE` cookie exceptions with an ALLOW for each of `sites`, keeping every
/// other entry (the per-origin ones `navigation` writes). Ermine owns the `*,` entries:
/// nothing else in it writes a cookie exception with a wildcard requesting origin.
fn write_third_party(ctx: &RequestContext, sites: &[String]) -> bool {
    let name = CefString::from(COOKIE_EXCEPTIONS);
    let Some(mut dict) = cef::dictionary_value_create() else {
        return false;
    };
    if let Some(current) = ctx.preference(Some(&name)).and_then(|v| v.dictionary()) {
        let mut keys = cef::CefStringList::new();
        current.keys(Some(&mut keys));
        for key in keys {
            if key.starts_with("*,") {
                continue;
            }
            let k = CefString::from(key.as_str());
            if let Some(mut v) = current.value(Some(&k)) {
                dict.set_value(Some(&k), Some(&mut v));
            }
        }
    }
    for site in sites {
        let Some(mut entry) = cef::dictionary_value_create() else {
            return false;
        };
        // CONTENT_SETTING_ALLOW
        entry.set_int(Some(&CefString::from("setting")), 1);
        let key = CefString::from(format!("*,{site}").as_str());
        dict.set_dictionary(Some(&key), Some(&mut entry));
    }
    let Some(mut value) = cef::value_create() else {
        return false;
    };
    value.set_dictionary(Some(&mut dict));
    // A non-empty error string, as in `set_pref`.
    let mut error = CefString::from(" ");
    if ctx.set_preference(Some(&name), Some(&mut value), Some(&mut error)) != 0 {
        if sites.is_empty() {
            tracing::debug!("third-party cookies: no per-site exceptions");
        } else {
            tracing::info!("third-party cookies allowed on the pages of {sites:?}");
        }
        true
    } else {
        tracing::warn!("{COOKIE_EXCEPTIONS}: not set: {}", error.to_string().trim());
        false
    }
}

fn write_globals(config: &Config) {
    let Some(ctx) = cef::request_context_get_global_context() else {
        return;
    };
    let mut want = Written {
        defaults: MAPPED
            .iter()
            .map(|m| (m.allow)(&config.get(m.setting)))
            .collect(),
        prefs: prefs(config),
        third_party: third_party_sites(config),
    };
    let Ok(mut guard) = WRITTEN.lock() else {
        return;
    };
    let had = guard.take().unwrap_or_default();
    for (i, m) in MAPPED.iter().enumerate() {
        if had.defaults.get(i) != Some(&want.defaults[i]) {
            ctx.set_content_setting(None, None, m.ty, value(want.defaults[i]));
            tracing::info!("{}: {} by default", m.setting, want.defaults[i]);
        }
    }
    for (i, (name, pref)) in want.prefs.iter().enumerate() {
        if had.prefs.get(i).map(|(_, p)| p) != Some(pref) {
            set_pref(&ctx, name, pref);
        }
    }
    // The first time too (`had` is empty), so entries a previous run left are replaced.
    if (had.prefs.is_empty() || had.third_party != want.third_party)
        && !write_third_party(&ctx, &want.third_party)
    {
        // Not written: try again on the next change.
        want.third_party = vec![String::new()];
    }
    *guard = Some(want);
}

fn set_pref(ctx: &RequestContext, name: &str, pref: &Pref) {
    let mut value = match pref {
        Pref::Default => None,
        _ => cef::value_create(),
    };
    if let Some(v) = &value {
        match pref {
            Pref::Bool(b) => v.set_bool(*b as i32),
            Pref::Int(n) => v.set_int(*n),
            Pref::Str(s) => v.set_string(Some(&CefString::from(s.as_str()))),
            Pref::List(items) => match cef::list_value_create() {
                Some(mut list) => {
                    for (i, item) in items.iter().enumerate() {
                        list.set_string(i, Some(&CefString::from(item.as_str())));
                    }
                    v.set_list(Some(&mut list))
                }
                None => 0,
            },
            Pref::EmptyDict => match cef::dictionary_value_create() {
                Some(mut dict) => v.set_dictionary(Some(&mut dict)),
                None => 0,
            },
            Pref::Default => 0,
        };
    }
    let name_s = CefString::from(name);
    // A non-empty error string: the cef crate passes an empty one as a null pointer, and
    // CEF refuses the call without a place to put its error.
    let mut error = CefString::from(" ");
    if ctx.set_preference(Some(&name_s), value.as_mut(), Some(&mut error)) != 0 {
        tracing::info!("preference {name} = {pref:?}");
    } else {
        tracing::warn!("preference {name}: not set: {}", error.to_string().trim());
    }
}

fn value(allow: bool) -> ContentSettingValues {
    if allow {
        ContentSettingValues::ALLOW
    } else {
        ContentSettingValues::BLOCK
    }
}

/// Before a navigation of any frame: for every mapped setting, an exception for `url`'s
/// origin when its pattern value differs from the global one, none otherwise (so the
/// profile does not collect the hosts visited). Ermine's own pages (`ermine://`) follow
/// the defaults: Chromium takes no exception for a custom scheme (verified 1.4: an ALLOW
/// for `ermine://bookmarks/` left its script off while JavaScript was off globally).
pub fn navigation(ctx: &RequestContext, url: &str) {
    let Ok(parsed) = url::Url::parse(url) else {
        return;
    };
    let Some(site) = origin_url(&parsed) else {
        return;
    };
    // The lock is not held across the CEF calls.
    let Some(values) = CONFIG.read().ok().and_then(|g| {
        let config = g.as_ref()?;
        Some(
            MAPPED
                .iter()
                .map(|m| {
                    let global = (m.allow)(&config.get(m.setting));
                    (global, (m.allow)(&config.get_for(m.setting, Some(url))))
                })
                .collect::<Vec<_>>(),
        )
    }) else {
        return;
    };
    let global_ctx = ctx.is_global() != 0;
    let site = CefString::from(site.as_str());
    for (m, (global, here)) in MAPPED.iter().zip(values) {
        // A cookie exception never allows what the default allows: any exception counts
        // as the user's choice for that origin and lets its cookies through as a third
        // party on every site (private windows wrote one for every page and frame).
        let cookies_default = m.ty == ContentSettingTypes::COOKIES && here && global;
        let setting = if (here == global && global_ctx) || cookies_default {
            ContentSettingValues::DEFAULT
        } else {
            value(here)
        };
        ctx.set_content_setting(Some(&site), Some(&site), m.ty, setting);
        if here != global {
            tracing::debug!(url, "{}: {here} here", m.setting);
        }
    }
}

/// The URL a content setting exception is stored under: the origin (`scheme://host:port/`)
/// of a web page, the file itself for `file:` (Chromium's patterns for files are paths);
/// `None` for the rest (`about:`, `data:`, `ermine:`, ...), which follow the defaults.
pub fn origin_url(url: &url::Url) -> Option<String> {
    match url.scheme() {
        "http" | "https" => {
            let host = url.host_str()?;
            Some(match url.port() {
                Some(p) => format!("{}://{host}:{p}/", url.scheme()),
                None => format!("{}://{host}/", url.scheme()),
            })
        }
        "file" => {
            let mut u = url.clone();
            u.set_query(None);
            u.set_fragment(None);
            Some(u.to_string())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        let o = |u: &str| origin_url(&url::Url::parse(u).unwrap());
        assert_eq!(
            o("http://localhost:8790/js.html?x#y").as_deref(),
            Some("http://localhost:8790/")
        );
        assert_eq!(
            o("https://www.example.com/a/b").as_deref(),
            Some("https://www.example.com/")
        );
        assert_eq!(o("ermine://start"), None);
        assert_eq!(
            o("file:///tmp/a.html?q").as_deref(),
            Some("file:///tmp/a.html")
        );
        assert_eq!(o("about:blank"), None);
        assert_eq!(o("data:text/html,x"), None);
    }

    #[test]
    fn accept_language_list() {
        assert_eq!(accept_languages("en-US,en;q=0.9"), "en-US,en");
        assert_eq!(accept_languages(" de-DE , de;q=0.8,,en "), "de-DE,de,en");
        assert_eq!(accept_languages(""), "");
    }

    #[test]
    fn cookie_values() {
        for (v, allow) in [
            ("all", true),
            ("no-3rdparty", true),
            ("no-unknown-3rdparty", true),
            ("never", false),
        ] {
            assert_eq!(cookies_allowed(&Value::Str(v.into())), allow, "{v}");
        }
    }
}
