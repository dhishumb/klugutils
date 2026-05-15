//! Yoink mobile — read-only Dioxus UI.
//!
//! The desktop preview (the default `cargo run` target) opens a window
//! and walks through pick-vault → unlock → entries. The same component
//! tree compiles for iOS and Android once the platform bridges
//! (document picker, biometric/keychain) are filled in.

mod platform;

use dioxus::prelude::*;
use platform::BiometricResult;
use std::time::Duration;
use uuid::Uuid;
use yoink_core::{
    Result,
    model::{Category, Entry, Vault},
    storage::VaultReader,
    vault,
};

const CLIPBOARD_CLEAR_SECS: u64 = 15;

fn main() {
    install_platform();
    dioxus::launch(App);
}

fn install_platform() {
    #[cfg(feature = "desktop")]
    {
        platform::install(Box::new(platform::desktop::DesktopPlatform::new()));
    }
    #[cfg(all(target_os = "android", feature = "mobile"))]
    {
        platform::install(Box::new(platform::android::AndroidPlatform::new()));
    }
}

/// Top-level screen the app is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    PickVault,
    Unlock,
    List,
    Detail(Uuid),
}

#[component]
fn App() -> Element {
    let initial_label = platform::current().last_vault_location();
    let initial_screen = if initial_label.is_some() {
        Screen::Unlock
    } else {
        Screen::PickVault
    };
    let screen = use_signal(|| initial_screen);
    let vault_path = use_signal::<Option<String>>(|| initial_label);
    let vault = use_signal::<Option<Vault>>(|| None);
    let remember = use_signal(|| false);

    rsx! {
        style { {include_str!("style.css")} }
        main {
            class: "yoink-root",
            header {
                class: "yoink-header",
                div { class: "title", "yoink" }
                div { class: "subtitle", "read-only mobile" }
            }
            div {
                class: "yoink-body",
                match *screen.read() {
                    Screen::PickVault => rsx! { PickVault { screen, vault_path } },
                    Screen::Unlock => rsx! { Unlock { screen, vault_path, vault, remember } },
                    Screen::List => rsx! { ListView { screen, vault } },
                    Screen::Detail(id) => rsx! { DetailView { screen, vault, entry_id: id } },
                }
            }
        }
    }
}

#[component]
fn PickVault(mut screen: Signal<Screen>, mut vault_path: Signal<Option<String>>) -> Element {
    rsx! {
        section { class: "picker",
            p { class: "muted",
                "Point yoink at the vault file on your device. ",
                "If you use a cloud drive, this is the file inside the synced folder."
            }
            button {
                class: "primary",
                onclick: move |_| {
                    if let Some(label) = platform::current().pick_vault() {
                        vault_path.set(Some(label));
                        screen.set(Screen::Unlock);
                    }
                },
                "Choose vault.yoink"
            }
        }
    }
}

#[component]
fn Unlock(
    screen: Signal<Screen>,
    vault_path: Signal<Option<String>>,
    vault: Signal<Option<Vault>>,
    remember: Signal<bool>,
) -> Element {
    let password = use_signal(String::new);
    let error = use_signal::<Option<String>>(|| None);
    let path_label = vault_path.read().clone().unwrap_or_default();
    let error_msg: Option<String> = error.read().as_ref().cloned();
    let remember_on = *remember.read();
    let biometric_supported = platform::current().biometric_available();
    let remember_label = if biometric_supported {
        "use biometric on this device"
    } else {
        "remember during this session"
    };

    // On mount: try a biometric unlock if a key is already stored.
    let _ = use_resource(move || async move {
        match platform::current().retrieve_master_key() {
            BiometricResult::Authenticated(key) => {
                attempt_unlock_with(screen, vault, &key, error);
            }
            _ => {}
        }
    });

    rsx! {
        section { class: "unlock",
            div { class: "vault-path muted", "{path_label}" }
            input {
                class: "password",
                r#type: "password",
                placeholder: "master password",
                oninput: move |e| {
                    let mut password = password;
                    password.set(e.value());
                },
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        try_unlock(screen, vault, password, error, remember);
                    }
                },
            }
            label { class: "checkbox-row",
                input {
                    r#type: "checkbox",
                    checked: remember_on,
                    onchange: move |e| {
                        let mut remember = remember;
                        remember.set(e.value() == "true");
                    },
                }
                span { "{remember_label}" }
            }
            button {
                class: "primary",
                onclick: move |_| {
                    try_unlock(screen, vault, password, error, remember);
                },
                "Unlock"
            }
            if let Some(err) = error_msg {
                div { class: "error", "{err}" }
            }
            button {
                class: "ghost",
                onclick: move |_| {
                    let mut password = password;
                    let mut error = error;
                    let mut screen = screen;
                    let mut vault_path = vault_path;
                    password.set(String::new());
                    error.set(None);
                    let _ = platform::current().clear_master_key();
                    let _ = platform::current().clear_vault_location();
                    vault_path.set(None);
                    screen.set(Screen::PickVault);
                },
                "Choose a different file"
            }
        }
    }
}

fn try_unlock(
    screen: Signal<Screen>,
    vault: Signal<Option<Vault>>,
    mut password: Signal<String>,
    error: Signal<Option<String>>,
    remember: Signal<bool>,
) {
    let pw_bytes = password.read().as_bytes().to_vec();
    let was_ok = attempt_unlock_with(screen, vault, &pw_bytes, error);
    password.set(String::new());
    if was_ok && *remember.read() {
        if let Err(e) = platform::current().store_master_key(&pw_bytes) {
            // Non-fatal: warn in the error slot but still let the user in.
            let mut error = error;
            error.set(Some(format!("biometric save failed: {e}")));
        }
    }
}

/// Decrypt the vault using bytes pulled from the platform vault picker.
/// On success, sets `vault` and transitions to the list screen; on
/// failure, populates `error`.
fn attempt_unlock_with(
    mut screen: Signal<Screen>,
    mut vault: Signal<Option<Vault>>,
    pw_bytes: &[u8],
    mut error: Signal<Option<String>>,
) -> bool {
    let storage = PlatformVaultStorage;
    match vault::load(&storage, pw_bytes) {
        Ok(v) => {
            vault.set(Some(v));
            error.set(None);
            screen.set(Screen::List);
            true
        }
        Err(e) => {
            error.set(Some(e.to_string()));
            false
        }
    }
}

#[component]
fn ListView(screen: Signal<Screen>, vault: Signal<Option<Vault>>) -> Element {
    let search = use_signal(String::new);
    let query = search.read().to_lowercase();

    let groups = build_groups(&vault, &query);
    let visible_count: usize = groups.iter().map(|(_, items)| items.len()).sum();

    rsx! {
        section { class: "list",
            input {
                class: "search",
                r#type: "text",
                placeholder: "search title, user, url, tag",
                oninput: move |e| {
                    let mut search = search;
                    search.set(e.value());
                },
            }
            div { class: "muted count-row",
                "{visible_count} entries"
            }
            if visible_count == 0 {
                div { class: "empty muted", "no entries match" }
            }
            for (label, entries) in groups {
                div { class: "group",
                    div { class: "group-header",
                        span { class: "group-label", "{label}" }
                        span { class: "group-count muted", "{entries.len()}" }
                    }
                    for entry in entries {
                        EntryRow { screen, entry }
                    }
                }
            }
        }
    }
}

#[component]
fn EntryRow(mut screen: Signal<Screen>, entry: Entry) -> Element {
    let id = entry.id;
    let title = entry.title.clone();
    let category_label = entry.category.label().to_string();
    let username = entry.username.clone().unwrap_or_default();
    rsx! {
        div {
            class: "entry",
            role: "button",
            onclick: move |_| {
                screen.set(Screen::Detail(id));
            },
            div { class: "entry-title", "{title}" }
            div { class: "entry-meta muted",
                "{category_label}"
                if !username.is_empty() {
                    " • {username}"
                }
            }
        }
    }
}

#[component]
fn DetailView(mut screen: Signal<Screen>, vault: Signal<Option<Vault>>, entry_id: Uuid) -> Element {
    // Look up the entry once, then drop the borrow.
    let entry: Option<Entry> = vault
        .read()
        .as_ref()
        .and_then(|v| v.entries.iter().find(|e| e.id == entry_id).cloned());

    let toast = use_signal::<Option<String>>(|| None);

    let Some(entry) = entry else {
        return rsx! {
            section { class: "detail",
                BackButton { screen }
                div { class: "error", "entry not found" }
            }
        };
    };

    let entry_for_copy = entry.clone();
    let password_for_copy = entry.password.clone();
    let title_for_copy = entry.title.clone();

    rsx! {
        section { class: "detail",
            BackButton { screen }
            div { class: "detail-header",
                div { class: "detail-title", "{entry.title}" }
                div { class: "detail-category muted", "{entry.category.label()}" }
            }
            div { class: "fields",
                if let Some(u) = entry.username.as_ref() {
                    Field { label: "username", value: u.clone(), copyable: true, toast }
                }
                if !entry.password.is_empty() {
                    PasswordField { value: entry.password.clone(), toast, title: title_for_copy.clone() }
                }
                if let Some(u) = entry.url.as_ref() {
                    Field { label: "url", value: u.clone(), copyable: true, toast }
                }
                if let Some(card) = entry.card.as_ref() {
                    if let Some(h) = card.holder.as_ref() {
                        Field { label: "cardholder", value: h.clone(), copyable: true, toast }
                    }
                    if let Some(n) = card.number.as_ref() {
                        SecretField { label: "number".to_string(), value: n.clone(), masked: mask_card_number(n), toast }
                    }
                    if let Some(x) = card.expiry.as_ref() {
                        Field { label: "expiry", value: x.clone(), copyable: true, toast }
                    }
                    if let Some(c) = card.cvv.as_ref() {
                        SecretField { label: "cvv".to_string(), value: c.clone(), masked: "•••".to_string(), toast }
                    }
                }
                if let Some(n) = entry.notes.as_ref() {
                    div { class: "field notes",
                        div { class: "field-label muted", "notes" }
                        div { class: "field-value notes-value", "{n}" }
                    }
                }
                if !entry.tags.is_empty() {
                    {
                        let tags_str = entry.tags.join(", ");
                        rsx! {
                            div { class: "field",
                                div { class: "field-label muted", "tags" }
                                div { class: "field-value", "{tags_str}" }
                            }
                        }
                    }
                }
            }
            // Suppress unused-variable warning for entry_for_copy + password_for_copy
            // (used via the components above through `value`/`title` props).
            div { style: "display:none", "{entry_for_copy.id}{password_for_copy.len()}" }
            if let Some(t) = toast.read().as_ref() {
                div { class: "toast", "{t}" }
            }
        }
    }
}

#[component]
fn BackButton(mut screen: Signal<Screen>) -> Element {
    rsx! {
        button {
            class: "back",
            onclick: move |_| screen.set(Screen::List),
            "‹ back"
        }
    }
}

#[component]
fn Field(label: String, value: String, copyable: bool, toast: Signal<Option<String>>) -> Element {
    let display = value.clone();
    let copy_value = value.clone();
    let toast_label = label.clone();
    rsx! {
        div { class: "field",
            div { class: "field-label muted", "{label}" }
            div { class: "field-row",
                div { class: "field-value", "{display}" }
                if copyable {
                    button {
                        class: "copy",
                        onclick: move |_| {
                            copy_with_autoclear(&copy_value);
                            let mut toast = toast;
                            toast.set(Some(format!("copied {} ({}s)", toast_label, CLIPBOARD_CLEAR_SECS)));
                        },
                        "copy"
                    }
                }
            }
        }
    }
}

#[component]
fn SecretField(
    label: String,
    value: String,
    masked: String,
    toast: Signal<Option<String>>,
) -> Element {
    let revealed = use_signal(|| false);
    let is_revealed = *revealed.read();
    let display = if is_revealed {
        value.clone()
    } else {
        masked.clone()
    };
    let copy_value = value.clone();
    let toast_label = label.clone();
    rsx! {
        div { class: "field",
            div { class: "field-label muted", "{label}" }
            div { class: "field-row",
                div { class: "field-value secret", "{display}" }
                button {
                    class: "reveal",
                    onclick: move |_| {
                        let mut revealed = revealed;
                        revealed.set(!is_revealed);
                    },
                    if is_revealed { "hide" } else { "show" }
                }
                button {
                    class: "copy",
                    onclick: move |_| {
                        copy_with_autoclear(&copy_value);
                        let mut toast = toast;
                        toast.set(Some(format!("copied {} ({}s)", toast_label, CLIPBOARD_CLEAR_SECS)));
                    },
                    "copy"
                }
            }
        }
    }
}

#[component]
fn PasswordField(value: String, title: String, toast: Signal<Option<String>>) -> Element {
    let revealed = use_signal(|| false);
    let is_revealed = *revealed.read();
    let display = if is_revealed {
        value.clone()
    } else {
        "•".repeat(value.chars().count().min(40))
    };
    let copy_value = value.clone();
    rsx! {
        div { class: "field password-field",
            div { class: "field-label muted", "password" }
            div { class: "field-row",
                div { class: "field-value secret", "{display}" }
                button {
                    class: "reveal",
                    onclick: move |_| {
                        let mut revealed = revealed;
                        revealed.set(!is_revealed);
                    },
                    if is_revealed { "hide" } else { "show" }
                }
                button {
                    class: "copy primary",
                    onclick: move |_| {
                        copy_with_autoclear(&copy_value);
                        let mut toast = toast;
                        toast.set(Some(format!("copied {} ({}s)", title, CLIPBOARD_CLEAR_SECS)));
                    },
                    "copy"
                }
            }
        }
    }
}

/// Group filtered entries by category in the order Login → Card → Note → custom.
fn build_groups(vault: &Signal<Option<Vault>>, query: &str) -> Vec<(String, Vec<Entry>)> {
    let Some(v) = vault.read().as_ref().cloned() else {
        return Vec::new();
    };
    let mut entries: Vec<Entry> = if query.is_empty() {
        v.entries.clone()
    } else {
        v.entries
            .iter()
            .filter(|e| e.matches(query))
            .cloned()
            .collect()
    };
    entries.sort_by(|a, b| {
        category_order(&a.category)
            .cmp(&category_order(&b.category))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });

    let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
    for e in entries {
        let label = e.category.label().to_string();
        match groups.last_mut() {
            Some((current, items)) if *current == label => items.push(e),
            _ => groups.push((label, vec![e])),
        }
    }
    groups
}

fn category_order(c: &Category) -> (u8, String) {
    match c {
        Category::Login => (0, String::new()),
        Category::CreditCard => (1, String::new()),
        Category::SecureNote => (2, String::new()),
        Category::Custom(n) => (3, n.to_lowercase()),
    }
}

fn mask_card_number(n: &str) -> String {
    let digit_count = n.chars().filter(|c| c.is_ascii_digit()).count();
    match digit_count {
        0 => String::new(),
        15 => "••• •••••• •••••".into(),
        16 => "•••• •••• •••• ••••".into(),
        other => "•".repeat(other),
    }
}

#[cfg(not(target_os = "android"))]
fn copy_with_autoclear(text: &str) {
    let owned = text.to_string();
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(owned.clone());
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(CLIPBOARD_CLEAR_SECS));
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Ok(current) = cb.get_text() {
                if current == owned {
                    let _ = cb.set_text(String::new());
                }
            }
        }
    });
}

// Android clipboard requires the Activity context. A real impl would
// JNI into android.content.ClipboardManager via a Kotlin helper, with a
// posted-delayed Runnable for the clear. Stub for now so the UI still
// renders — the "copy" toast appears but nothing actually copies.
#[cfg(target_os = "android")]
fn copy_with_autoclear(_text: &str) {
    // TODO: JNI call into a ClipboardBridge.copyWithAutoclear() method.
}

/// `VaultReader` that delegates to the current `Platform` impl.
/// Desktop reads bytes from a filesystem `PathBuf` stored after the
/// rfd dialog; Android reads bytes through `ContentResolver` against
/// a persisted document URI.
struct PlatformVaultStorage;

impl VaultReader for PlatformVaultStorage {
    fn exists(&self) -> bool {
        platform::current().last_vault_location().is_some()
    }

    fn load_bytes(&self) -> Result<Vec<u8>> {
        platform::current()
            .read_vault_bytes()
            .map_err(yoink_core::Error::Msg)
    }
}
