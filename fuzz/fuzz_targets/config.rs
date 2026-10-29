//! config.toml / autoconfig.toml: the layered loader with `[[pattern]]` overrides, the
//! per-URL lookup, `ermine --check-config`, and what the shell builds from the result
//! (key mappings and bindings into the mode manager, as `apply_config` does).
//!
//! Invariants: nothing panics; what Ermine writes to autoconfig.toml it reads back
//! without a warning, and writes the same again.

#![no_main]

use std::sync::OnceLock;
use std::time::Instant;

use ermine_core::config::{Config, Scope, Value};
use ermine_core::keyparser::InputConfig;
use ermine_core::keys::{KeyEvent, KeySequence, Platform};
use ermine_core::modeman::ModeManager;
use libfuzzer_sys::fuzz_target;

const URLS: &[&str] = &[
    "https://example.com/",
    "https://sub.example.com:8080/path/x?q=1#f",
    "http://[::1]/",
    "file:///tmp/a.html",
    "ermine://settings/",
];

const SETTINGS: &[&str] = &[
    "content.javascript.enabled",
    "content.images",
    "zoom.default",
    "content.headers.user_agent",
    "auth.cookies.persist_session",
    "colors.webpage.darkmode.enabled",
];

fn defaults() -> &'static InputConfig {
    static D: OnceLock<InputConfig> = OnceLock::new();
    D.get_or_init(InputConfig::with_defaults)
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let _ = ermine_core::check::check(&[("config.toml", text)]);

    let mut cfg = Config::new();
    if cfg.load_toml(text, Scope::File).is_err() {
        return;
    }
    for name in SETTINGS {
        for url in URLS {
            let _ = cfg.get_for(name, Some(url));
        }
    }

    // What `:set` would persist: the same document loaded as autoconfig.toml.
    let mut auto = Config::new();
    let _ = auto.load_toml(text, Scope::Auto);
    let written = auto.persistent_toml();
    let mut back = Config::new();
    let warnings = back
        .load_toml(&written, Scope::Auto)
        .expect("autoconfig.toml written then refused");
    assert!(
        warnings.is_empty(),
        "autoconfig.toml written then warned: {warnings:?}\n{written}"
    );
    assert_eq!(back.persistent_toml(), written);

    // The shell's `apply_config`, minus the CEF side.
    let mut input = defaults().clone();
    input.platform = Platform::Other;
    if let Value::Dict(mappings) = cfg.get("bindings.key_mappings") {
        input.key_mappings.clear();
        for (from, to) in mappings {
            if let (Ok(a), Ok(b)) = (
                KeySequence::parse(&from),
                KeySequence::parse(to.as_str().unwrap_or("")),
            ) {
                input.key_mappings.insert(a, b);
            }
        }
    }
    let mut typed = Vec::new();
    for (mode, key, command) in cfg.user_bindings() {
        if let Ok(seq) = KeySequence::parse(&key) {
            typed.push(seq.clone());
            input.bind(&mode, seq, &command);
        }
    }
    let _ = cfg.get_aliases();
    let mut modeman = ModeManager::new(input);
    let now = Instant::now();
    for seq in typed.iter().take(8) {
        for k in seq.iter() {
            modeman.handle_keypress(&KeyEvent::from_info(*k), false, now);
        }
        let _ = modeman.take_events();
    }
});
