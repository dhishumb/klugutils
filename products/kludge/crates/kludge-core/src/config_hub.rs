//! The server's config documents: the store, the parsed snapshot every
//! session reads, and reload.
//!
//! One [`ConfigHub`] per process (it lives in `Services`). It owns the
//! [`ConfigStore`] and a parsed [`Snapshot`] of the four user documents
//! plus the active profile overlay. Readers take cheap clones of the
//! snapshot's pieces; [`ConfigHub::reload`] re-reads the store, swaps the
//! snapshot and bumps [`ConfigHub::generation`]. Every consumer that must
//! follow a reload (the shared `ChatPane`, each session's `App` and its
//! tabs) compares the generation on its own tick — so a save from any
//! source (`!reload`, a CLI `config import`, the Settings tab) reaches
//! every attached terminal without anyone pushing to anyone.
//!
//! Load order per document: the explicit override file (`$KLUDGE_CONFIG_PATH`
//! / `$KLUDGE_DEBUG_CONFIG` / `$KLUDGE_RULES_PATH`, tests and isolated
//! daemons only) -> the store row -> the built-in default. The one-time
//! import of legacy `<data dir>/*.toml` files (and, 8.8.0, the config's
//! paths after a data-dir move) runs in [`ConfigHub::open`] before
//! anything is read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use kludge_config::{Config, DEFAULT_TOML};
use kludge_dap::{DEFAULT_DEBUG_TOML, DebugConfig};
use kludge_storage::{ConfigStore, KvHandle, doc, is_valid_doc};

use crate::keymaps::{DEFAULT_KEYMAPS_TOML, KeyMap};
use crate::rules::{DEFAULT_RULES_TOML, Rules, UserRules};

/// Label `!rules` shows for user rules that came from the store.
pub const STORE_RULES_LABEL: &str = "config store: rules";

/// Explicit override files. When one is set, that file wins over the
/// store for its document.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    pub config: Option<PathBuf>,
    pub debug: Option<PathBuf>,
    pub rules: Option<PathBuf>,
}

impl Overrides {
    /// `$KLUDGE_CONFIG_PATH`, `$KLUDGE_DEBUG_CONFIG`, `$KLUDGE_RULES_PATH`.
    pub fn from_env() -> Self {
        Self {
            config: Config::override_path(),
            debug: DebugConfig::override_path(),
            rules: crate::rules::user_rules_override(),
        }
    }

    /// The override file that wins over the store for document `name`,
    /// with the variable naming it (`config`, `debug`, `rules`; no other
    /// document has one).
    pub fn for_doc(&self, name: &str) -> Option<(&'static str, &Path)> {
        let (var, path) = match name {
            doc::CONFIG => ("$KLUDGE_CONFIG_PATH", &self.config),
            doc::DEBUG => ("$KLUDGE_DEBUG_CONFIG", &self.debug),
            doc::RULES => ("$KLUDGE_RULES_PATH", &self.rules),
            _ => return None,
        };
        path.as_deref().map(|p| (var, p))
    }
}

/// Non-fatal problems from the last load, surfaced in the chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Warnings {
    pub config: Option<String>,
    pub keymap: Vec<String>,
    pub debug: Option<String>,
}

impl Warnings {
    /// Every warning as a `tag: message` line.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(w) = &self.config {
            out.push(format!("config: {w}"));
        }
        out.extend(self.keymap.iter().map(|w| format!("keymaps: {w}")));
        if let Some(w) = &self.debug {
            out.push(format!("debug: {w}"));
        }
        out
    }
}

/// Everything parsed from the documents at one point in time.
#[derive(Clone)]
pub struct Snapshot {
    pub config: Arc<Config>,
    pub keymap: KeyMap,
    pub debug: DebugConfig,
    pub user_rules: Option<UserRules>,
    pub warnings: Warnings,
}

/// The built-in text of a document that has never been saved.
pub fn default_text(name: &str) -> &'static str {
    match name {
        doc::CONFIG => DEFAULT_TOML,
        doc::KEYMAPS => DEFAULT_KEYMAPS_TOML,
        doc::DEBUG => DEFAULT_DEBUG_TOML,
        doc::RULES => DEFAULT_RULES_TOML,
        _ => "",
    }
}

/// Parse `text` as document `name` with its real deserializer. `Err` is
/// the message to show; the document must not be saved.
pub fn validate(name: &str, text: &str) -> Result<(), String> {
    if !is_valid_doc(name) {
        return Err(format!(
            "unknown config document `{name}` (expected config, keymaps, debug, rules or profile:<name>)"
        ));
    }
    // A syntax error is fatal for every document, keymaps included.
    toml::from_str::<toml::Value>(text).map_err(|e| e.to_string())?;
    match name {
        doc::CONFIG => Config::from_toml_str(text).map(|_| ()),
        doc::DEBUG => DebugConfig::parse(text).map(|_| ()),
        doc::RULES => Rules::parse_user(text),
        doc::KEYMAPS => Ok(()),
        // A profile overlay is a partial config.
        _ => Config::from_toml_str(text).map(|_| ()),
    }
}

/// First-start work on a store: the one-time import of the legacy files
/// in its data dir `data_dir` (a no-op once the store has a `config`
/// row), then (8.8.0) the config's paths into the other data dir moved
/// into this one ([`crate::data_move`]: after `klug migrate` renamed
/// `~/.kludge` to `~/.klugutils/data/kludge`, or back). Returns log
/// lines, one per imported file, moved path or error. Nothing is seeded: a
/// document with no row loads its built-in default ([`default_text`]), so
/// a fresh start writes nothing and later default changes still reach
/// anyone who never saved that document.
pub fn prepare_store(store: &ConfigStore, data_dir: Option<&Path>) -> Vec<String> {
    let Some(data_dir) = data_dir else {
        return Vec::new();
    };
    let mut lines = match store.import_legacy_files(data_dir) {
        Ok(r) => r.log_lines(),
        Err(e) => vec![format!("config: import failed: {e}")],
    };
    if let Some(folders) = crate::data_move::Folders::for_store(data_dir) {
        lines.extend(crate::data_move::move_paths(store, &folders));
    }
    lines
}

/// Read an override file. Missing means "use the default", like a store
/// with no row; any other error is a warning.
pub(crate) fn read_override(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// One document's text: override file -> store row -> `None`. A read
/// error is pushed to `errs` and treated as "no row".
fn fetch(
    rows: &HashMap<String, String>,
    name: &str,
    override_path: Option<&Path>,
    errs: &mut Vec<String>,
) -> Option<String> {
    match override_path {
        Some(p) => read_override(p).unwrap_or_else(|e| {
            errs.push(e);
            None
        }),
        None => rows.get(name).cloned(),
    }
}

/// Parse every document into a [`Snapshot`], following the load order.
pub fn load_snapshot(store: &ConfigStore, ov: &Overrides) -> Snapshot {
    let mut cfg_errs = Vec::new();
    // One scan for every document; a failed read loads the defaults.
    let rows = store.load_all().unwrap_or_else(|e| {
        cfg_errs.push(format!("store unreadable, using defaults: {e}"));
        HashMap::new()
    });
    let base = fetch(&rows, doc::CONFIG, ov.config.as_deref(), &mut cfg_errs)
        .unwrap_or_else(|| DEFAULT_TOML.to_string());
    let lookup = |name: &str| -> Result<Option<String>, String> {
        let d = doc::profile(name);
        if !is_valid_doc(&d) {
            return Err(format!("`{name}` is not a valid profile name"));
        }
        Ok(rows.get(&d).cloned())
    };
    let (config, config_warning) = Config::load_from(&base, &lookup);
    cfg_errs.extend(config_warning);
    let config_warning = (!cfg_errs.is_empty()).then(|| cfg_errs.join("\n"));

    let mut keymap_warnings = Vec::new();
    let keymap_text = fetch(&rows, doc::KEYMAPS, None, &mut keymap_warnings)
        .unwrap_or_else(|| DEFAULT_KEYMAPS_TOML.to_string());
    let (keymap, parse_warnings) = KeyMap::parse(&keymap_text);
    keymap_warnings.extend(parse_warnings);

    let mut debug_errs = Vec::new();
    let debug = match fetch(&rows, doc::DEBUG, ov.debug.as_deref(), &mut debug_errs) {
        Some(t) => DebugConfig::parse(&t).unwrap_or_else(|e| {
            debug_errs.push(format!("parse: {e}"));
            DebugConfig::default()
        }),
        None => DebugConfig::default(),
    };
    let debug_warning = (!debug_errs.is_empty()).then(|| debug_errs.join("\n"));

    // Rules warnings are the chat's to report (it parses them per view).
    let mut rules_errs = Vec::new();
    let user_rules =
        fetch(&rows, doc::RULES, ov.rules.as_deref(), &mut rules_errs).map(|text| UserRules {
            label: ov
                .rules
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| STORE_RULES_LABEL.to_string()),
            text,
        });
    let config_warning = match (config_warning, rules_errs.is_empty()) {
        (w, true) => w,
        (w, false) => Some(
            w.into_iter()
                .chain(rules_errs.iter().map(|e| format!("rules: {e}")))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    };

    Snapshot {
        config: Arc::new(config),
        keymap,
        debug,
        user_rules,
        warnings: Warnings {
            config: config_warning,
            keymap: keymap_warnings,
            debug: debug_warning,
        },
    }
}

/// The store plus the parsed snapshot every session reads.
pub struct ConfigHub {
    store: ConfigStore,
    overrides: Overrides,
    snap: RwLock<Snapshot>,
    generation: AtomicU64,
}

impl ConfigHub {
    /// Open over `kv`: [`prepare_store`] in the store's data dir (when
    /// given), then load. Each import line is written
    /// to stderr — the server log under the daemon.
    pub fn open(kv: KvHandle, data_dir: Option<&Path>, overrides: Overrides) -> Arc<Self> {
        let store = ConfigStore::new(kv);
        for line in prepare_store(&store, data_dir) {
            eprintln!("kludge: {line}");
        }
        let snap = load_snapshot(&store, &overrides);
        Arc::new(Self {
            store,
            overrides,
            snap: RwLock::new(snap),
            generation: AtomicU64::new(0),
        })
    }

    /// A hub whose current config is `config` rather than the store's —
    /// for fixtures that want a specific config without writing it. A
    /// later [`ConfigHub::reload`] reads the store as usual.
    #[cfg(test)]
    pub fn with_config(kv: KvHandle, config: Config) -> Arc<Self> {
        let store = ConfigStore::new(kv);
        let overrides = Overrides::default();
        let mut snap = load_snapshot(&store, &overrides);
        snap.config = Arc::new(config);
        snap.warnings = Warnings::default();
        Arc::new(Self {
            store,
            overrides,
            snap: RwLock::new(snap),
            generation: AtomicU64::new(0),
        })
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Snapshot> {
        self.snap.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The store the documents live in (history / restore for the
    /// Settings tab; tests read rows through it).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn store(&self) -> &ConfigStore {
        &self.store
    }

    /// The current parsed config.
    pub fn config(&self) -> Arc<Config> {
        self.read().config.clone()
    }

    /// The current global keymap additions.
    pub fn keymap(&self) -> KeyMap {
        self.read().keymap.clone()
    }

    /// The current launch configurations.
    pub fn debug(&self) -> DebugConfig {
        self.read().debug.clone()
    }

    /// The user rules text, if any.
    pub fn user_rules(&self) -> Option<UserRules> {
        self.read().user_rules.clone()
    }

    /// Warnings from the last load.
    pub fn warnings(&self) -> Warnings {
        self.read().warnings.clone()
    }

    /// Bumped by every reload; consumers compare it on their tick.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Re-read every document from the store, swap the snapshot, apply
    /// the process-wide overlay background and bump the generation.
    /// Returns the new load's warnings. Does store I/O: never call it
    /// under the chat lock.
    pub fn reload(&self) -> Warnings {
        let snap = load_snapshot(&self.store, &self.overrides);
        kludge_tab_api::overlay::set_background(kludge_tab_api::overlay::rgb(
            snap.config.ui.overlay_rgb(),
        ));
        let warnings = snap.warnings.clone();
        *self.snap.write().unwrap_or_else(|e| e.into_inner()) = snap;
        self.generation.fetch_add(1, Ordering::AcqRel);
        warnings
    }

    /// Validate `text` as document `name`, save it (history first) and
    /// reload. `Err` means nothing was saved.
    pub fn put(&self, name: &str, text: &str) -> Result<Warnings, String> {
        validate(name, text)?;
        self.store.save(name, text)?;
        Ok(self.reload())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_store(tag: &str) -> (KvHandle, PathBuf) {
        let dir = crate::search::test_dir(&format!("cfghub-{tag}"));
        let db = kludge_storage::SqliteStore::open(dir.join("kludge.db")).expect("sqlite");
        (Arc::new(db), dir)
    }

    fn as_value(c: &Config) -> toml::Value {
        toml::Value::try_from(c).unwrap()
    }

    /// Plan test 3: an empty store loads `DEFAULT_TOML`'s config without
    /// writing a row; an override file still wins.
    #[test]
    fn empty_store_loads_the_defaults_and_an_override_wins() {
        let (kv, dir) = temp_store("defaults");
        let hub = ConfigHub::open(kv.clone(), None, Overrides::default());
        let (want, _) = Config::load_from(DEFAULT_TOML, &|_| Ok(None));
        assert_eq!(as_value(&hub.config()), as_value(&want));
        assert_eq!(hub.warnings(), Warnings::default());
        assert!(
            hub.store().docs().unwrap().is_empty(),
            "a fresh start writes nothing: defaults are built in, not seeded"
        );
        assert!(hub.debug().launch.is_empty());
        assert_eq!(hub.user_rules(), None);

        let file = dir.join("override.toml");
        std::fs::write(&file, "[editor]\ntab_width = 7\n").unwrap();
        let ov = Overrides {
            config: Some(file.clone()),
            ..Overrides::default()
        };
        let snap = load_snapshot(hub.store(), &ov);
        assert_eq!(
            snap.config.editor.tab_width, 7,
            "$KLUDGE_CONFIG_PATH wins over the row"
        );
        // A missing override file is "no document": the default, not the row.
        std::fs::remove_file(&file).unwrap();
        hub.store()
            .save(doc::CONFIG, "[editor]\ntab_width = 5\n")
            .unwrap();
        let snap = load_snapshot(hub.store(), &ov);
        assert_eq!(snap.config.editor.tab_width, want.editor.tab_width);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan test 4 (through the store): `[profile] active = "work"` picks
    /// up the `profile:work` document.
    #[test]
    fn profile_document_overlays_the_base() {
        if std::env::var_os("KLUDGE_PROFILE").is_some() {
            return;
        }
        let (kv, dir) = temp_store("profile");
        let store = ConfigStore::new(kv.clone());
        store
            .save(
                doc::CONFIG,
                "[profile]\nactive = \"work\"\n[editor]\ntab_width = 8\nwrap = true\n",
            )
            .unwrap();
        store
            .save("profile:work", "[editor]\ntab_width = 3\n")
            .unwrap();
        let hub = ConfigHub::open(kv, None, Overrides::default());
        assert_eq!(hub.config().editor.tab_width, 3);
        assert!(hub.config().editor.wrap);
        assert_eq!(hub.warnings().config, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn put_validates_saves_and_bumps_the_generation() {
        let (kv, dir) = temp_store("put");
        let hub = ConfigHub::open(kv, None, Overrides::default());
        let g0 = hub.generation();
        let err = hub
            .put(doc::CONFIG, "[editor]\ntab_width = \"x\"\n")
            .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(hub.generation(), g0, "a rejected document reloads nothing");
        assert_eq!(
            hub.store().load(doc::CONFIG).unwrap(),
            None,
            "nothing saved"
        );
        assert!(hub.put("nope", "").is_err());
        assert!(
            hub.put(doc::KEYMAPS, "[[[").is_err(),
            "syntax errors are fatal for keymaps too"
        );

        hub.put(doc::CONFIG, "[editor]\ntab_width = 6\n").unwrap();
        assert_eq!(hub.generation(), g0 + 1);
        assert_eq!(hub.config().editor.tab_width, 6);
        hub.put(doc::CONFIG, "[editor]\ntab_width = 5\n").unwrap();
        assert_eq!(hub.config().editor.tab_width, 5);
        assert_eq!(
            hub.store().history(doc::CONFIG).unwrap()[0].text,
            "[editor]\ntab_width = 6\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_default_document_validates() {
        for name in doc::FIXED {
            validate(name, default_text(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let (_, w) = KeyMap::parse(DEFAULT_KEYMAPS_TOML);
        assert!(w.is_empty(), "{w:?}");
    }
}
