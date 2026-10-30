//! `spellcheck.languages` as Chromium's profile preferences `spellcheck.dictionaries` and
//! `browser.enable_spellchecking` on the global request context.
//!
//! Spell checking works in Alloy style as it is: a misspelled word is underlined once its
//! field is edited while the window is active (Blink does not check in an inactive
//! window, so a background test instance shows no underlines; verified 1.4.0 on macOS).
//! An empty list keeps Chromium's default (on); a list replaces the dictionaries. macOS
//! checks with the system spell checker, which detects the language itself: with
//! `["de-DE"]` or `["en-US"]` German and English words both passed and misspellings in
//! either were underlined, so on macOS the list has no visible effect. Linux checks with
//! Hunspell dictionaries per language, where the list decides (not verified).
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
    let langs = config.get_str_list(SETTING);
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
