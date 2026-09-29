//! Config documents in the database.
//!
//! Each user-level config document (`config`, `keymaps`, `debug`,
//! `rules`, `profile:<name>`) is one row of KV table [`DOCS_TABLE`]:
//! key = the document name, value = the TOML text, verbatim — comments
//! and ordering survive, and parsing stays in the crate that owns the
//! schema. Every save appends the *previous* text to [`HISTORY_TABLE`]
//! as `<doc>/<unix_ms>`; the newest [`HISTORY_KEEP`] per document are
//! kept. [`META_TABLE`] records when each document was last saved.
//!
//! [`ConfigStore::import_legacy_files`] is the one-time move of the old
//! `~/.kludge/*.toml` files into the store.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::traits::{KvHandle, StorageResult};

/// One row per document: key = name, value = TOML text.
pub const DOCS_TABLE: &str = "config/docs";
/// Previous versions: key = `<doc>/<unix_ms>`, value = the replaced text.
pub const HISTORY_TABLE: &str = "config/history";
/// Last-saved time per document: key = name, value = unix ms (decimal).
pub const META_TABLE: &str = "config/meta";
/// History entries kept per document.
pub const HISTORY_KEEP: usize = 20;

/// Document names. Everything else is refused by [`is_valid_doc`].
pub mod doc {
    /// `config.toml` — the main config.
    pub const CONFIG: &str = "config";
    /// `keymaps.toml` — global keymap additions.
    pub const KEYMAPS: &str = "keymaps";
    /// `debug.toml` — DAP launch configurations.
    pub const DEBUG: &str = "debug";
    /// `rules.toml` — the user-level rules (a repo's own
    /// `.kludge/rules.toml` stays a file).
    pub const RULES: &str = "rules";
    /// Prefix of a profile overlay document: `profile:<name>`.
    pub const PROFILE_PREFIX: &str = "profile:";
    /// The fixed documents, in display order.
    pub const FIXED: [&str; 4] = [CONFIG, KEYMAPS, DEBUG, RULES];

    /// The document name of profile `name`.
    pub fn profile(name: &str) -> String {
        format!("{PROFILE_PREFIX}{name}")
    }
}

/// True for a fixed document name or `profile:<name>` with a sane name
/// (ASCII letters, digits, `-`, `_`, `.`; not empty).
pub fn is_valid_doc(name: &str) -> bool {
    if doc::FIXED.contains(&name) {
        return true;
    }
    name.strip_prefix(doc::PROFILE_PREFIX).is_some_and(|p| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}

/// One saved-over version of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    /// The history row key (`<doc>/<unix_ms>`) — pass to
    /// [`ConfigStore::restore`].
    pub id: String,
    /// When this text was replaced, unix ms.
    pub saved_ms: u64,
    /// The text as it was before that save.
    pub text: String,
}

/// A stored document, for listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocInfo {
    pub name: String,
    /// Last save, unix ms; `None` for a row written before meta existed.
    pub saved_ms: Option<u64>,
    pub bytes: usize,
}

/// What [`ConfigStore::import_legacy_files`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// `(document, source file, where it was moved)` per imported file.
    pub imported: Vec<(String, PathBuf, PathBuf)>,
    /// Files that could not be read / moved, with the reason.
    pub errors: Vec<String>,
    /// True when the store already had a `config` row, so nothing ran.
    pub skipped: bool,
}

impl ImportReport {
    /// One log line per file (and per error).
    pub fn log_lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .imported
            .iter()
            .map(|(d, from, to)| {
                format!(
                    "config: imported {} as `{d}` (moved to {})",
                    from.display(),
                    to.display()
                )
            })
            .collect();
        out.extend(self.errors.iter().map(|e| format!("config: import: {e}")));
        out
    }
}

/// The config documents over any [`KvHandle`].
#[derive(Clone)]
pub struct ConfigStore {
    kv: KvHandle,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn check(doc: &str) -> StorageResult<()> {
    if is_valid_doc(doc) {
        Ok(())
    } else {
        Err(format!(
            "unknown config document `{doc}` (expected config, keymaps, debug, rules or profile:<name>)"
        ))
    }
}

fn utf8(bytes: Vec<u8>, what: &str) -> StorageResult<String> {
    String::from_utf8(bytes).map_err(|e| format!("{what}: not UTF-8: {e}"))
}

impl ConfigStore {
    /// Wrap `kv`. Opens nothing; tables are created on first write.
    pub fn new(kv: KvHandle) -> Self {
        Self { kv }
    }

    /// The document's text, or `None` when it has never been saved.
    pub fn load(&self, doc: &str) -> StorageResult<Option<String>> {
        check(doc)?;
        match self.kv.get(DOCS_TABLE, doc.as_bytes())? {
            Some(b) => Ok(Some(utf8(b, doc)?)),
            None => Ok(None),
        }
    }

    /// Every stored document's text in one scan, keyed by name — what a
    /// full config load reads, so startup costs one query, not five.
    pub fn load_all(&self) -> StorageResult<std::collections::HashMap<String, String>> {
        let mut out = std::collections::HashMap::new();
        for (k, v) in self.kv.iter(DOCS_TABLE, 0, usize::MAX)? {
            let name = utf8(k, "document name")?;
            let text = utf8(v, &name)?;
            out.insert(name, text);
        }
        Ok(out)
    }

    /// Save `text` as `doc`. The previous text (if any, and if it
    /// differs) goes to history first; history is then trimmed to the
    /// newest [`HISTORY_KEEP`].
    pub fn save(&self, doc: &str, text: &str) -> StorageResult<()> {
        check(doc)?;
        let now = now_ms();
        if let Some(prev) = self.load(doc)?
            && prev != text
        {
            self.push_history(doc, &prev, now)?;
        }
        self.kv.put(DOCS_TABLE, doc.as_bytes(), text.as_bytes())?;
        self.kv
            .put(META_TABLE, doc.as_bytes(), now.to_string().as_bytes())?;
        Ok(())
    }

    /// Remove `doc`; its last text goes to history like a save.
    pub fn remove(&self, doc: &str) -> StorageResult<()> {
        check(doc)?;
        if let Some(prev) = self.load(doc)? {
            self.push_history(doc, &prev, now_ms())?;
        }
        self.kv.delete(DOCS_TABLE, doc.as_bytes())?;
        self.kv.delete(META_TABLE, doc.as_bytes())
    }

    fn push_history(&self, doc: &str, text: &str, now: u64) -> StorageResult<()> {
        let mut entries = self.history(doc)?;
        // Keys order the history, so they must be strictly increasing:
        // two saves inside one millisecond (or a clock step back) take
        // the next free millisecond after the newest entry.
        let ms = entries
            .iter()
            .map(|e| e.saved_ms + 1)
            .max()
            .map_or(now, |next| next.max(now));
        let id = format!("{doc}/{ms}");
        self.kv.put(HISTORY_TABLE, id.as_bytes(), text.as_bytes())?;
        entries.insert(
            0,
            HistoryEntry {
                id,
                saved_ms: ms,
                text: String::new(),
            },
        );
        entries.sort_by_key(|e| std::cmp::Reverse(e.saved_ms));
        for old in entries.iter().skip(HISTORY_KEEP) {
            self.kv.delete(HISTORY_TABLE, old.id.as_bytes())?;
        }
        Ok(())
    }

    /// Previous versions of `doc`, newest first.
    pub fn history(&self, doc: &str) -> StorageResult<Vec<HistoryEntry>> {
        check(doc)?;
        let prefix = format!("{doc}/");
        let mut out = Vec::new();
        for (k, v) in self.kv.iter(HISTORY_TABLE, 0, usize::MAX)? {
            let Ok(key) = String::from_utf8(k) else {
                continue;
            };
            let Some(ms) = key
                .strip_prefix(&prefix)
                .and_then(|rest| rest.parse::<u64>().ok())
            else {
                continue;
            };
            out.push(HistoryEntry {
                id: key,
                saved_ms: ms,
                text: String::from_utf8_lossy(&v).into_owned(),
            });
        }
        out.sort_by_key(|e| std::cmp::Reverse(e.saved_ms));
        Ok(out)
    }

    /// Make history entry `id` the current text of `doc`. This is a save
    /// like any other, so the text it replaces becomes a new entry.
    pub fn restore(&self, doc: &str, id: &str) -> StorageResult<()> {
        check(doc)?;
        if !id.starts_with(&format!("{doc}/")) {
            return Err(format!("history entry `{id}` does not belong to `{doc}`"));
        }
        let text = self
            .kv
            .get(HISTORY_TABLE, id.as_bytes())?
            .ok_or_else(|| format!("no history entry `{id}`"))?;
        self.save(doc, &utf8(text, id)?)
    }

    /// Every stored document: the fixed ones first, then profiles by name.
    pub fn docs(&self) -> StorageResult<Vec<DocInfo>> {
        let meta: std::collections::HashMap<String, u64> = self
            .kv
            .iter(META_TABLE, 0, usize::MAX)?
            .into_iter()
            .filter_map(|(k, v)| {
                let k = String::from_utf8(k).ok()?;
                let v = std::str::from_utf8(&v).ok()?.parse().ok()?;
                Some((k, v))
            })
            .collect();
        let mut out: Vec<DocInfo> = self
            .kv
            .iter(DOCS_TABLE, 0, usize::MAX)?
            .into_iter()
            .filter_map(|(k, v)| {
                let name = String::from_utf8(k).ok()?;
                Some(DocInfo {
                    saved_ms: meta.get(&name).copied(),
                    bytes: v.len(),
                    name,
                })
            })
            .collect();
        let rank = |n: &str| {
            doc::FIXED
                .iter()
                .position(|f| *f == n)
                .unwrap_or(doc::FIXED.len())
        };
        out.sort_by(|a, b| rank(&a.name).cmp(&rank(&b.name)).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// One-time move of the legacy files under `<home>/.kludge/` into
    /// the store. Runs only while the store has no `config` row, so it is
    /// idempotent: `config.toml`, `keymaps.toml`, `debug.toml`,
    /// `rules.toml` and `profiles/*.toml` are saved as their documents
    /// and then moved (never deleted) into `<home>/.kludge/imported/`.
    pub fn import_legacy_files(&self, home: &Path) -> StorageResult<ImportReport> {
        let mut report = ImportReport::default();
        if self.kv.get(DOCS_TABLE, doc::CONFIG.as_bytes())?.is_some() {
            report.skipped = true;
            return Ok(report);
        }
        let root = home.join(".kludge");
        let imported = root.join("imported");
        let mut files: Vec<(String, PathBuf, PathBuf)> = doc::FIXED
            .iter()
            .map(|d| {
                let name = format!("{d}.toml");
                (d.to_string(), root.join(&name), imported.join(&name))
            })
            .collect();
        if let Ok(rd) = std::fs::read_dir(root.join("profiles")) {
            let mut profiles: Vec<PathBuf> = rd
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml") && p.is_file())
                .collect();
            profiles.sort();
            for p in profiles {
                let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let d = doc::profile(stem);
                if !is_valid_doc(&d) {
                    report
                        .errors
                        .push(format!("{}: not a usable profile name", p.display()));
                    continue;
                }
                let to = imported
                    .join("profiles")
                    .join(p.file_name().unwrap_or_default());
                files.push((d, p, to));
            }
        }
        // `config` goes last: it is the "already imported" marker, so a
        // failure part-way leaves the next start to try the rest again.
        files.rotate_left(1);
        for (d, from, to) in files {
            if !from.is_file() {
                continue;
            }
            let text = match std::fs::read_to_string(&from) {
                Ok(t) => t,
                Err(e) => {
                    report.errors.push(format!("{}: {e}", from.display()));
                    continue;
                }
            };
            self.save(&d, &text)?;
            let to = free_path(to);
            let moved = to
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|_| std::fs::rename(&from, &to));
            match moved {
                Ok(()) => report.imported.push((d, from, to)),
                Err(e) => report.errors.push(format!(
                    "{} imported but not moved to {}: {e}",
                    from.display(),
                    to.display()
                )),
            }
        }
        Ok(report)
    }
}

/// `path`, or `path.<n>` for the first `n` that doesn't exist yet — an
/// earlier import's file is never overwritten.
fn free_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    (1..)
        .map(|n| {
            let mut s = path.clone().into_os_string();
            s.push(format!(".{n}"));
            PathBuf::from(s)
        })
        .find(|p| !p.exists())
        .unwrap_or(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::traits::KvStore;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    type Rows = BTreeMap<(String, Vec<u8>), Vec<u8>>;

    /// In-memory `KvStore` — enough for the store's logic.
    #[derive(Default)]
    pub(crate) struct MemKv(Mutex<Rows>);

    impl KvStore for MemKv {
        fn get(&self, t: &str, k: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(&(t.to_string(), k.to_vec()))
                .cloned())
        }
        fn put(&self, t: &str, k: &[u8], v: &[u8]) -> StorageResult<()> {
            self.0
                .lock()
                .unwrap()
                .insert((t.to_string(), k.to_vec()), v.to_vec());
            Ok(())
        }
        fn delete(&self, t: &str, k: &[u8]) -> StorageResult<()> {
            self.0.lock().unwrap().remove(&(t.to_string(), k.to_vec()));
            Ok(())
        }
        fn iter(
            &self,
            t: &str,
            skip: usize,
            limit: usize,
        ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|((tt, _), _)| tt == t)
                .skip(skip)
                .take(limit)
                .map(|((_, k), v)| (k.clone(), v.clone()))
                .collect())
        }
        fn iter_keys(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
            Ok(self
                .iter(t, skip, limit)?
                .into_iter()
                .map(|(k, _)| k)
                .collect())
        }
        fn len(&self, t: &str) -> StorageResult<usize> {
            Ok(self.iter(t, 0, usize::MAX)?.len())
        }
        fn clear(&self, t: &str) -> StorageResult<()> {
            self.0.lock().unwrap().retain(|(tt, _), _| tt != t);
            Ok(())
        }
        fn tables(&self) -> StorageResult<Vec<String>> {
            let mut v: Vec<String> = self
                .0
                .lock()
                .unwrap()
                .keys()
                .map(|(t, _)| t.clone())
                .collect();
            v.dedup();
            Ok(v)
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
    }

    fn store() -> ConfigStore {
        ConfigStore::new(Arc::new(MemKv::default()))
    }

    fn temp_home(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "kludge-cfgstore-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn doc_names_are_a_closed_set() {
        for d in doc::FIXED {
            assert!(is_valid_doc(d));
        }
        assert!(is_valid_doc("profile:work"));
        assert!(is_valid_doc("profile:dev-2.local"));
        assert!(!is_valid_doc("profile:"));
        assert!(!is_valid_doc("profile:../x"));
        assert!(!is_valid_doc("settings"));
        assert!(store().load("nope").is_err());
        assert!(store().save("nope", "x").is_err());
    }

    /// Plan test 1: save/load each doc; history keeps 20; restore makes
    /// a new history entry.
    #[test]
    fn round_trip_history_and_restore() {
        let s = store();
        for d in doc::FIXED.iter().copied().chain(["profile:work"]) {
            assert_eq!(s.load(d).unwrap(), None);
            let text = format!("# {d}\n[x]\ny = 1\n");
            s.save(d, &text).unwrap();
            assert_eq!(s.load(d).unwrap().as_deref(), Some(text.as_str()));
            assert!(
                s.history(d).unwrap().is_empty(),
                "a first save has nothing to keep"
            );
        }

        for i in 0..25 {
            s.save(doc::CONFIG, &format!("v = {i}\n")).unwrap();
        }
        let h = s.history(doc::CONFIG).unwrap();
        assert_eq!(h.len(), HISTORY_KEEP, "history keeps {HISTORY_KEEP}");
        assert_eq!(
            h[0].text, "v = 23\n",
            "newest first: the text the last save replaced"
        );
        assert_eq!(h[HISTORY_KEEP - 1].text, "v = 4\n");
        assert!(h.windows(2).all(|w| w[0].saved_ms > w[1].saved_ms));
        // Other documents' history is untouched by config's trimming.
        assert!(s.history(doc::KEYMAPS).unwrap().is_empty());

        // Saving identical text is not a new version.
        s.save(doc::CONFIG, "v = 24\n").unwrap();
        assert_eq!(s.history(doc::CONFIG).unwrap()[0].text, "v = 23\n");

        let target = h.iter().find(|e| e.text == "v = 10\n").unwrap().id.clone();
        s.restore(doc::CONFIG, &target).unwrap();
        assert_eq!(s.load(doc::CONFIG).unwrap().as_deref(), Some("v = 10\n"));
        let after = s.history(doc::CONFIG).unwrap();
        assert_eq!(after.len(), HISTORY_KEEP);
        assert_eq!(
            after[0].text, "v = 24\n",
            "restore saved the replaced text as history"
        );
        assert!(
            s.restore(doc::KEYMAPS, &target).is_err(),
            "an entry restores only its own doc"
        );

        let names: Vec<String> = s.docs().unwrap().into_iter().map(|d| d.name).collect();
        assert_eq!(
            names,
            ["config", "keymaps", "debug", "rules", "profile:work"]
        );
        assert!(s.docs().unwrap().iter().all(|d| d.saved_ms.is_some()));

        s.remove("profile:work").unwrap();
        assert_eq!(s.load("profile:work").unwrap(), None);
        assert_eq!(s.history("profile:work").unwrap().len(), 1);
    }

    /// Plan test 2: a temp `~/.kludge` with the four files and a profile
    /// -> rows equal the files, files moved to `imported/`, a second run
    /// imports nothing.
    #[test]
    fn first_run_import_moves_files_once() {
        let home = temp_home("import");
        let root = home.join(".kludge");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        let texts = [
            ("config", "# mine\n[editor]\ntab_width = 2\n"),
            ("keymaps", "[global]\n\"F2\" = \"chat.focus\"\n"),
            (
                "debug",
                "[[launch]]\nname = \"x\"\nadapter = \"lldb-dap\"\nprogram = \"p\"\n",
            ),
            ("rules", "[agent_use]\nrules = [\"be terse\"]\n"),
        ];
        for (d, t) in texts {
            std::fs::write(root.join(format!("{d}.toml")), t).unwrap();
        }
        std::fs::write(
            root.join("profiles").join("work.toml"),
            "[ui]\noverlay_background = \"none\"\n",
        )
        .unwrap();

        let s = store();
        let r = s.import_legacy_files(&home).unwrap();
        assert!(!r.skipped);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.imported.len(), 5);
        assert_eq!(r.log_lines().len(), 5, "one log line per file");
        for (d, t) in texts {
            assert_eq!(s.load(d).unwrap().as_deref(), Some(t), "{d}");
            assert!(!root.join(format!("{d}.toml")).exists(), "{d} moved away");
            let moved = std::fs::read_to_string(root.join("imported").join(format!("{d}.toml")));
            assert_eq!(moved.unwrap(), t, "{d} kept, not deleted");
        }
        assert_eq!(
            s.load("profile:work").unwrap().as_deref(),
            Some("[ui]\noverlay_background = \"none\"\n")
        );
        assert!(
            root.join("imported")
                .join("profiles")
                .join("work.toml")
                .is_file()
        );

        // Second start: the config row exists, so nothing is read or moved
        // - not even a file dropped back in.
        std::fs::write(root.join("config.toml"), "# new\n").unwrap();
        let again = s.import_legacy_files(&home).unwrap();
        assert!(again.skipped);
        assert!(again.imported.is_empty());
        assert_eq!(s.load("config").unwrap().as_deref(), Some(texts[0].1));
        assert!(root.join("config.toml").exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn import_without_config_file_still_moves_the_rest_and_never_overwrites() {
        let home = temp_home("partial");
        let root = home.join(".kludge");
        std::fs::create_dir_all(root.join("imported")).unwrap();
        std::fs::write(root.join("keymaps.toml"), "[global]\n").unwrap();
        std::fs::write(root.join("imported").join("keymaps.toml"), "older\n").unwrap();
        let s = store();
        let r = s.import_legacy_files(&home).unwrap();
        assert_eq!(r.imported.len(), 1);
        assert_eq!(s.load("keymaps").unwrap().as_deref(), Some("[global]\n"));
        assert_eq!(
            std::fs::read_to_string(root.join("imported").join("keymaps.toml")).unwrap(),
            "older\n",
            "an earlier import is never overwritten"
        );
        assert!(root.join("imported").join("keymaps.toml.1").is_file());
        // No config row yet, so a later start looks again - and finds nothing.
        let again = s.import_legacy_files(&home).unwrap();
        assert!(!again.skipped && again.imported.is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The store over the real backend, not just the in-memory one.
    #[test]
    fn round_trips_through_lance() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = temp_home("lance");
        let lance = crate::LanceStore::open(dir.join("lance"), rt.handle().clone()).unwrap();
        let s = ConfigStore::new(Arc::new(lance));
        s.save("config", "a = 1\n").unwrap();
        s.save("config", "a = 2\n").unwrap();
        assert_eq!(s.load("config").unwrap().as_deref(), Some("a = 2\n"));
        assert_eq!(s.history("config").unwrap()[0].text, "a = 1\n");
        assert_eq!(s.docs().unwrap().len(), 1);
        drop(s);
        drop(rt);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
