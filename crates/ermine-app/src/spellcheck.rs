//! `spellcheck.languages` as Chromium's profile preferences `spellcheck.dictionaries` and
//! `browser.enable_spellchecking` on the global request context.
//!
//! Spell checking works in Alloy style: a misspelled word is underlined once its field is
//! edited while the window is active (Blink does not check in an inactive window; verified
//! 1.4.0 on macOS), and a right click on it opens CEF's default context menu with the
//! suggestions and "Add to dictionary" (verified on Linux with CEF 156: a suggestion
//! replaces the word). macOS checks with the system spell checker, which detects the language itself:
//! with `["de-DE"]` or `["en-US"]` German and English words both passed and misspellings
//! in either were underlined, so on macOS the list has no visible effect. Linux checks
//! with a Hunspell dictionary per language, which Chromium downloads into the profile
//! (`cache/cef/Dictionaries/en-US-10-2.bdic`) once `spellcheck.dictionaries` names it.
//! Nothing in CEF fills that list (Chrome's settings do), so with it empty Linux checked
//! nothing: an empty `spellcheck.languages` now stands for the languages of
//! `content.headers.accept_language` that name a region (`default_languages`), else the
//! locale's (`LANG`).
//!
//! Since 2.0.0 a dictionary is downloaded only for a language the user named: on Linux the
//! languages an empty `spellcheck.languages` stands for are kept only when their
//! dictionary is in the profile already (`downloaded`), so a default start asks Google's
//! dictionary server (Chromium's `redirector.gvt1.com`) for nothing. Naming a language
//! downloads its dictionary once, as before.
//!
//! Preferences are written on the UI thread once CEF runs (`ready`); before that `sync`
//! only keeps the list. `set_preference` needs an initialised error string: the `cef`
//! crate passes a default `CefString` as a null pointer, and CEF's C API refuses the call
//! (returns 0) without one, which is why earlier attempts "failed for every pref".

use cef::{CefString, ImplListValue, ImplPreferenceManager, ImplValue};
use ermine_core::config::Config;
use std::sync::Mutex;

const SETTING: &str = "spellcheck.languages";

/// The languages last kept, and whether CEF runs (`ready` was called).
static STATE: Mutex<(Vec<String>, bool)> = Mutex::new((Vec::new(), false));

/// The config changed (or was loaded): keep the list and, once CEF runs, apply it.
pub fn sync(config: &Config) {
    let mut langs = config.get_str_list(SETTING);
    if langs.is_empty() {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|v| std::env::var(v).ok().filter(|v| !v.is_empty()));
        langs = default_languages(
            &config.get_string("content.headers.accept_language"),
            locale.as_deref(),
        );
        if cfg!(target_os = "linux") {
            langs.retain(|l| downloaded(l));
        }
    }
    let ready = {
        let Ok(mut g) = STATE.lock() else { return };
        if g.0 == langs && g.1 {
            return;
        }
        g.0 = langs.clone();
        g.1
    };
    if ready {
        apply(&langs);
    }
}

/// CEF is up: apply the list kept by `sync`.
pub fn ready() {
    let langs = {
        let Ok(mut g) = STATE.lock() else { return };
        g.1 = true;
        g.0.clone()
    };
    apply(&langs);
}

/// The dictionaries for an empty `spellcheck.languages`: the languages of the
/// Accept-Language header that name a region (`en-US,en;q=0.9` -> `en-US`; Chromium's
/// dictionaries are per region), else the locale's (`de_DE.UTF-8` -> `de-DE`). Empty:
/// none to name, Chromium's own default.
fn default_languages(accept_language: &str, locale: Option<&str>) -> Vec<String> {
    let region = |l: &str| {
        let (lang, country) = l.split_once('-')?;
        let ok = lang.len() == 2
            && country.len() == 2
            && lang.chars().all(|c| c.is_ascii_alphabetic())
            && country.chars().all(|c| c.is_ascii_alphabetic());
        ok.then(|| {
            format!(
                "{}-{}",
                lang.to_ascii_lowercase(),
                country.to_ascii_uppercase()
            )
        })
    };
    let mut out: Vec<String> = Vec::new();
    for l in crate::site_settings::accept_languages(accept_language).split(',') {
        if let Some(l) = region(l.trim())
            && !out.contains(&l)
        {
            out.push(l);
        }
    }
    if out.is_empty()
        && let Some(l) = locale
            .map(|l| l.split(['.', '@']).next().unwrap_or("").replace('_', "-"))
            .and_then(|l| region(&l))
    {
        out.push(l);
    }
    out
}

/// Whether the profile holds a Hunspell dictionary for `lang` (`en-US-10-2.bdic`).
fn downloaded(lang: &str) -> bool {
    let dir = crate::ermine_dir().join("cache/cef/Dictionaries");
    let prefix = format!("{lang}-");
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(&prefix) && name.ends_with(".bdic")
        })
    })
}

fn apply(langs: &[String]) {
    let Some(ctx) = cef::request_context_get_global_context() else {
        return;
    };
    if langs.is_empty() {
        // Back to Chromium's defaults.
        set(&ctx, "spellcheck.dictionaries", None);
        set(&ctx, "browser.enable_spellchecking", None);
        return;
    }
    let Some(list) = cef::list_value_create() else {
        return;
    };
    list.set_size(langs.len());
    for (i, lang) in langs.iter().enumerate() {
        list.set_string(i, Some(&CefString::from(lang.as_str())));
    }
    let dictionaries = cef::value_create();
    let enabled = cef::value_create();
    if let (Some(d), Some(e)) = (&dictionaries, &enabled) {
        d.set_list(Some(&mut list.clone()));
        e.set_bool(1);
        set(&ctx, "spellcheck.dictionaries", Some(d.clone()));
        set(&ctx, "browser.enable_spellchecking", Some(e.clone()));
    }
    tracing::info!("spellcheck: {}", langs.join(", "));
}

/// `None` restores the preference's default.
fn set(ctx: &cef::RequestContext, name: &str, value: Option<cef::Value>) {
    let mut value = value;
    let mut error = CefString::from(" ");
    if ctx.set_preference(
        Some(&CefString::from(name)),
        value.as_mut(),
        Some(&mut error),
    ) == 0
    {
        tracing::warn!("spellcheck: {name}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_languages_name_a_region() {
        let d = |a: &str, l: Option<&str>| default_languages(a, l);
        assert_eq!(d("en-US,en;q=0.9", None), ["en-US"]);
        assert_eq!(
            d("de-de, en-US;q=0.8, de-DE;q=0.5", Some("C")),
            ["de-DE", "en-US"]
        );
        assert_eq!(d("de,en;q=0.5", Some("de_DE.UTF-8")), ["de-DE"]);
        assert_eq!(d("", Some("pt_BR@latin")), ["pt-BR"]);
        assert_eq!(d("", Some("C.UTF-8")), Vec::<String>::new());
        assert_eq!(d("", None), Vec::<String>::new());
        assert_eq!(d("zh-Hant-TW", None), Vec::<String>::new());
    }
}
