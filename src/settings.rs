use dioxus::prelude::*;

use crate::config;

#[component]
pub fn SettingsPanel(on_close: EventHandler<()>) -> Element {
    let mut cfg = use_signal(config::get);

    rsx! {
        div {
            style: "display:flex; flex-direction:column; height:100%; \
                    color:inherit; font-size:13px;",

            div {
                style: "display:flex; align-items:center; justify-content:space-between; \
                        padding-bottom:8px; border-bottom:1px solid var(--hoarder-border);",
                div { style:"display:flex; gap:8px; align-items:baseline;",
                    h1 { style:"margin:0; font-size:13px; font-weight:600; letter-spacing:0.04em; \
                                text-transform:uppercase; opacity:0.7;", "Settings" }
                    span { style:"font-size:10px; opacity:0.45;",
                           "saves as you type" }
                }
                button {
                    style: "background:var(--hoarder-input-bg); border:1px solid var(--hoarder-input-border); \
                            color:inherit; cursor:pointer; font-size:12px; padding:3px 10px; \
                            border-radius:5px; line-height:1;",
                    onclick: move |_| on_close.call(()),
                    "Done"
                }
            }

            div {
                style: "flex:1; overflow-y:auto; padding:8px 4px 0 0; \
                        scrollbar-width:thin;",

                SectionTitle { label: "Appearance" }
                BoolField {
                    label: "Follow system theme",
                    value: matches!(cfg.read().theme, config::Theme::Auto),
                    hint: "Adapts to macOS light/dark mode. Turn off to use custom colors.",
                    onchange: move |v: bool| {
                        let theme = if v { config::Theme::Auto } else { config::Theme::Custom };
                        cfg.write().theme = theme;
                        config::update(|c| c.theme = theme);
                    },
                }
                if matches!(cfg.read().theme, config::Theme::Custom) {
                    TextField {
                        label: "Background",
                        value: cfg.read().background_color.clone(),
                        hint: "e.g. rgba(28,28,30,0.85) · #1e1e1e · transparent",
                        swatch: Some(cfg.read().background_color.clone()),
                        oninput: move |v: String| {
                            cfg.write().background_color = v.clone();
                            config::update(|c| c.background_color = v);
                        },
                    }
                    TextField {
                        label: "Text color",
                        value: cfg.read().text_color.clone(),
                        hint: "e.g. #f0f0f0 · white",
                        swatch: Some(cfg.read().text_color.clone()),
                        oninput: move |v: String| {
                            cfg.write().text_color = v.clone();
                            config::update(|c| c.text_color = v);
                        },
                    }
                }

                SectionTitle { label: "Layout" }
                NumberField {
                    label: "Width (px)",
                    value: cfg.read().popup_width as i64,
                    hint: "Popup width. Live — applies immediately.",
                    oninput: move |n: i64| {
                        let n = n.clamp(240, 2000) as u32;
                        cfg.write().popup_width = n;
                        config::update(|c| c.popup_width = n);
                    },
                }
                NumberField {
                    label: "Height (px)",
                    value: cfg.read().popup_height as i64,
                    hint: "Popup height. Live — applies immediately.",
                    oninput: move |n: i64| {
                        let n = n.clamp(200, 2000) as u32;
                        cfg.write().popup_height = n;
                        config::update(|c| c.popup_height = n);
                    },
                }
                NumberField {
                    label: "Top margin",
                    value: cfg.read().margin_top as i64,
                    hint: "Pixels from the top of the screen.",
                    oninput: move |n: i64| {
                        let n = n.clamp(0, 200) as i32;
                        cfg.write().margin_top = n;
                        config::update(|c| c.margin_top = n);
                    },
                }
                NumberField {
                    label: "Right margin",
                    value: cfg.read().margin_right as i64,
                    hint: "Pixels from the right edge of the screen.",
                    oninput: move |n: i64| {
                        let n = n.clamp(0, 200) as i32;
                        cfg.write().margin_right = n;
                        config::update(|c| c.margin_right = n);
                    },
                }

                SectionTitle { label: "Capture" }
                NumberField {
                    label: "History size",
                    value: cfg.read().history_size as i64,
                    hint: "Number of clipboard items to remember (FIFO).",
                    oninput: move |n: i64| {
                        let n = n.clamp(1, 1000) as usize;
                        cfg.write().history_size = n;
                        config::update(|c| c.history_size = n);
                    },
                }
                NumberField {
                    label: "Max item size (KB)",
                    value: (cfg.read().max_entry_bytes / 1024) as i64,
                    hint: "Copies larger than this are not recorded. Bounds memory use: at worst history is size × this.",
                    oninput: move |n: i64| {
                        let kb = n.clamp(1, 64 * 1024) as usize;
                        cfg.write().max_entry_bytes = kb * 1024;
                        config::update(|c| c.max_entry_bytes = kb * 1024);
                    },
                }
                BoolField {
                    label: "Pause capture",
                    value: cfg.read().capture_paused,
                    hint: "Stop recording new clipboard items.",
                    onchange: move |v: bool| {
                        cfg.write().capture_paused = v;
                        config::update(|c| c.capture_paused = v);
                    },
                }
                BoolField {
                    label: "Persist history across restarts",
                    value: cfg.read().persist_history,
                    hint: "Save clipboard history to disk. Disable for privacy — recently-copied items stay in memory only.",
                    onchange: move |v: bool| {
                        cfg.write().persist_history = v;
                        config::update(|c| c.persist_history = v);
                        if !v {
                            crate::clipboard::clear_persisted_history();
                        }
                    },
                }
                BoolField {
                    label: "Skip password-manager copies",
                    value: cfg.read().skip_sensitive_clipboard,
                    hint: "Don't capture clipboard items tagged sensitive by 1Password, Bitwarden, Keychain Access, etc. (org.nspasteboard.ConcealedType / TransientType / AutoGeneratedType).",
                    onchange: move |v: bool| {
                        cfg.write().skip_sensitive_clipboard = v;
                        config::update(|c| c.skip_sensitive_clipboard = v);
                    },
                }

                SectionTitle { label: "Startup" }
                BoolField {
                    label: "Launch at login",
                    value: cfg.read().autostart,
                    hint: "Open Hoarder automatically when you log in.",
                    onchange: move |v: bool| {
                        cfg.write().autostart = v;
                        config::update(|c| c.autostart = v);
                        crate::autostart::apply(v);
                    },
                }

                SectionTitle { label: "Keybinds" }
                TextField {
                    label: "Toggle popup",
                    value: cfg.read().toggle_hotkey.clone(),
                    hint: "Restart required. Format: Modifier+Key, e.g. CmdOrCtrl+Shift+V · Alt+Space · Super+P",
                    swatch: None,
                    oninput: move |v: String| {
                        cfg.write().toggle_hotkey = v.clone();
                        config::update(|c| c.toggle_hotkey = v);
                    },
                }

                ConfigPathRow {}

                div {
                    style: "margin-top:18px; padding-top:12px; border-top:1px solid var(--hoarder-border); \
                            display:flex; justify-content:flex-end;",
                    button {
                        style: "background:rgba(220,60,60,0.18); \
                                border:1px solid rgba(220,60,60,0.40); \
                                color:inherit; cursor:pointer; font-size:12px; padding:5px 12px; \
                                border-radius:5px; line-height:1;",
                        onclick: move |_| {
                            eprintln!("hoarder: quit (Settings button)");
                            crate::quit_now();
                            #[allow(unreachable_code)]
                            ()
                        },
                        "Quit Hoarder"
                    }
                }
            }
        }
    }
}

#[component]
fn SectionTitle(label: String) -> Element {
    rsx! {
        h2 {
            style: "margin:12px 0 4px; font-size:10px; font-weight:600; letter-spacing:0.08em; \
                    text-transform:uppercase; opacity:0.45;",
            "{label}"
        }
    }
}

#[component]
fn TextField(
    label: String,
    value: String,
    hint: String,
    swatch: Option<String>,
    oninput: EventHandler<String>,
) -> Element {
    rsx! {
        div { style: "padding:5px 0;",
            div { style:"display:flex; gap:8px; align-items:center;",
                label { style:"flex:0 0 110px; font-size:12px; opacity:0.85;", "{label}" }
                if let Some(color) = swatch.clone() {
                    div { style: "width:14px; height:14px; border-radius:3px; \
                                  border:1px solid rgba(255,255,255,0.15); background:{color}; \
                                  flex-shrink:0;" }
                }
                input {
                    r#type: "text",
                    value: "{value}",
                    style: "flex:1; padding:3px 6px; \
                            background:var(--hoarder-input-bg); \
                            border:1px solid var(--hoarder-input-border); border-radius:4px; \
                            color:inherit; font-size:12px; font-family:inherit; outline:none;",
                    oninput: move |e| oninput.call(e.value()),
                }
            }
            div { style:"font-size:10px; opacity:0.45; margin:1px 0 0 118px;", "{hint}" }
        }
    }
}

#[component]
fn NumberField(
    label: String,
    value: i64,
    hint: String,
    oninput: EventHandler<i64>,
) -> Element {
    // Buffer the input locally so the user can type freely without each
    // keystroke triggering clamp-and-snap behavior. Commit on blur or Enter.
    let mut text = use_signal(|| value.to_string());

    let mut commit = move || {
        let s = text.peek().clone();
        match s.trim().parse::<i64>() {
            Ok(n) => oninput.call(n),
            Err(_) => text.set(value.to_string()), // revert on invalid
        }
    };

    rsx! {
        div { style: "padding:5px 0;",
            div { style:"display:flex; gap:8px; align-items:center;",
                label { style:"flex:0 0 110px; font-size:12px; opacity:0.85;", "{label}" }
                input {
                    r#type: "number",
                    value: "{text.read()}",
                    style: "flex:1; padding:3px 6px; \
                            background:var(--hoarder-input-bg); \
                            border:1px solid var(--hoarder-input-border); border-radius:4px; \
                            color:inherit; font-size:12px; font-family:inherit; outline:none;",
                    oninput: move |e| text.set(e.value()),
                    onblur: move |_| commit(),
                    onkeydown: move |e: KeyboardEvent| {
                        if e.key() == Key::Enter {
                            e.prevent_default();
                            commit();
                        }
                    },
                }
            }
            div { style:"font-size:10px; opacity:0.45; margin:1px 0 0 118px;",
                  "{hint} (commit with Enter or click away)" }
        }
    }
}

#[component]
fn BoolField(
    label: String,
    value: bool,
    hint: String,
    onchange: EventHandler<bool>,
) -> Element {
    rsx! {
        div { style: "padding:5px 0;",
            div { style:"display:flex; gap:8px; align-items:center;",
                label { style:"flex:1; font-size:12px; opacity:0.85;", "{label}" }
                input {
                    r#type: "checkbox",
                    checked: value,
                    style: "width:14px; height:14px;",
                    onchange: move |_| onchange.call(!value),
                }
            }
            div { style:"font-size:10px; opacity:0.45; margin:1px 0 0 0;", "{hint}" }
        }
    }
}

#[component]
fn ConfigPathRow() -> Element {
    let path = config::path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(unavailable)".to_string());
    rsx! {
        div {
            style: "margin-top:14px; padding:6px 8px; background:var(--hoarder-hover); \
                    border-radius:4px; font-size:10px; font-family:ui-monospace,SFMono-Regular,monospace; \
                    opacity:0.5; word-break:break-all;",
            "{path}"
        }
    }
}
