//! `content.tracking_params`: the click ids taken out of a page's or frame's URL before
//! the request goes out (`on_before_resource_load`, CEF's IO thread, navigations only;
//! changing the request's URL makes CEF redirect it). The rewriting itself is
//! `ermine_core::urlclean`. A URL without a query never takes the lock; the config copy
//! is kept only while some `[[pattern]]` sets the list.

use ermine_core::config::Config;
use std::sync::RwLock;

const SETTING: &str = "content.tracking_params";

struct State {
    params: Vec<String>,
    /// The config, for `get_for`, while a pattern sets the list.
    patterns: Option<Config>,
}

static STATE: RwLock<State> = RwLock::new(State {
    params: Vec::new(),
    patterns: None,
});

/// The config changed (or was loaded).
pub fn sync(config: &Config) {
    let params = config.get_str_list(SETTING);
    let patterns = (!config.pattern_values(SETTING).is_empty()).then(|| config.clone());
    if let Ok(mut s) = STATE.write() {
        *s = State { params, patterns };
    }
}

/// `url` without its tracking parameters and the names taken out, or `None` when it
/// keeps them all (also when the setting is `[]`).
pub fn strip(url: &str) -> Option<(String, Vec<String>)> {
    if !url.contains('?') {
        return None;
    }
    let state = STATE.read().ok()?;
    match &state.patterns {
        Some(config) => {
            let params: Vec<String> = config
                .get_for(SETTING, Some(url))
                .as_list()?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            ermine_core::urlclean::strip_params(url, &params)
        }
        None => ermine_core::urlclean::strip_params(url, &state.params),
    }
}
