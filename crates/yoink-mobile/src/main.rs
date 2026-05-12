//! Yoink mobile — read-only Dioxus UI.
//!
//! The desktop preview (the default `cargo run` target) opens a window
//! and walks through pick-vault → unlock → entries. The same component
//! tree compiles for iOS and Android once the platform bridges
//! (document picker, biometric/keychain) are filled in.

use dioxus::prelude::*;
use std::path::PathBuf;
use yoink_core::{
    model::{Entry, Vault},
    storage::VaultReader,
    vault, Result,
};

fn main() {
    dioxus::launch(App);
}

/// Top-level screen the app is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    PickVault,
    Unlock,
    List,
}

#[component]
fn App() -> Element {
    let screen = use_signal(|| Screen::PickVault);
    let vault_path = use_signal::<Option<PathBuf>>(|| None);
    let vault = use_signal::<Option<Vault>>(|| None);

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
                    Screen::Unlock => rsx! { Unlock { screen, vault_path, vault } },
                    Screen::List => rsx! { ListView { vault } },
                }
            }
        }
    }
}

#[component]
fn PickVault(
    mut screen: Signal<Screen>,
    mut vault_path: Signal<Option<PathBuf>>,
) -> Element {
    rsx! {
        section { class: "picker",
            p { class: "muted",
                "Point yoink at the vault file on your device. ",
                "If you use a cloud drive, this is the file inside the synced folder."
            }
            button {
                class: "primary",
                onclick: move |_| {
                    if let Some(path) = pick_vault_file() {
                        vault_path.set(Some(path));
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
    vault_path: Signal<Option<PathBuf>>,
    vault: Signal<Option<Vault>>,
) -> Element {
    let password = use_signal(String::new);
    let error = use_signal::<Option<String>>(|| None);
    let path_label = vault_path
        .read()
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let error_msg: Option<String> = error.read().as_ref().cloned();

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
                        try_unlock(screen, vault_path, vault, password, error);
                    }
                },
            }
            button {
                class: "primary",
                onclick: move |_| {
                    try_unlock(screen, vault_path, vault, password, error);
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
                    password.set(String::new());
                    error.set(None);
                    screen.set(Screen::PickVault);
                },
                "Choose a different file"
            }
        }
    }
}

fn try_unlock(
    mut screen: Signal<Screen>,
    vault_path: Signal<Option<PathBuf>>,
    mut vault: Signal<Option<Vault>>,
    mut password: Signal<String>,
    mut error: Signal<Option<String>>,
) {
    let Some(path) = vault_path.read().clone() else {
        error.set(Some("no vault path selected".into()));
        return;
    };
    // Clone the password out before borrowing-mutating any signals.
    let pw_bytes = password.read().as_bytes().to_vec();
    let storage = FileStorage::new(path);
    match vault::load(&storage, &pw_bytes) {
        Ok(v) => {
            vault.set(Some(v));
            password.set(String::new());
            error.set(None);
            screen.set(Screen::List);
        }
        Err(e) => {
            error.set(Some(e.to_string()));
            password.set(String::new());
        }
    }
}

#[component]
fn ListView(vault: Signal<Option<Vault>>) -> Element {
    let entries: Vec<Entry> = vault
        .read()
        .as_ref()
        .map(|v| v.entries.clone())
        .unwrap_or_default();

    rsx! {
        section { class: "list",
            div { class: "muted", "{entries.len()} entries" }
            if entries.is_empty() {
                div { class: "empty muted", "no entries in this vault" }
            }
            for e in entries {
                div { class: "entry",
                    div { class: "entry-title", "{e.title}" }
                    div { class: "entry-meta muted",
                        "{e.category.label()}"
                        if let Some(u) = e.username.as_deref() {
                            " • "
                            "{u}"
                        }
                    }
                }
            }
        }
    }
}

/// Minimal `VaultReader` backed by a filesystem path. Mobile builds will
/// replace this with a reader that drives `NSFileCoordinator` /
/// `DocumentFile` through a security-scoped bookmark.
struct FileStorage {
    path: PathBuf,
}

impl FileStorage {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl VaultReader for FileStorage {
    fn exists(&self) -> bool {
        self.path.exists()
    }

    fn load_bytes(&self) -> Result<Vec<u8>> {
        Ok(std::fs::read(&self.path)?)
    }
}

#[cfg(feature = "desktop")]
fn pick_vault_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("yoink vault", &["yoink"])
        .set_title("Choose vault.yoink")
        .pick_file()
}

#[cfg(not(feature = "desktop"))]
fn pick_vault_file() -> Option<PathBuf> {
    // Mobile bridge — wired in a later commit. iOS will use
    // UIDocumentPickerViewController; Android will use the Storage
    // Access Framework's OPEN_DOCUMENT intent.
    None
}
