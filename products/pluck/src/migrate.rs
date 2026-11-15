//! One-time move of the pre-3.0 data (the app was called Hoarder and kept
//! it in `~/.hoarder`) into `~/.pluck` (decision 13). Runs in the daemon
//! after the log is up and before anything reads `config.json`, the key
//! or the store.
//!
//! It acts only when `~/.pluck/items.json` does not exist, `~/.hoarder`
//! does, and `~/.hoarder` has no `MIGRATED-TO-PLUCK` marker; otherwise it
//! does nothing, so it is idempotent. When it acts:
//!
//! - Everything is written under `~/.pluck`'s own key (since 3.17.0 the
//!   Keychain item `crypto::init` resolved before this runs): each file is
//!   decrypted with the old `.key` and encrypted with that key. Only when
//!   no key is given (tests) is the old `.key` copied as before.
//! - Items: a 2.7+ `items.json` is carried over as is; the older
//!   `permanent.json` (→ `pinned: true`) + `history.json` (→ `pinned:
//!   false`) pair is converted. Encrypted and pre-encryption plaintext
//!   files both read. `blobs/` is copied.
//! - `secrets.json` is copied with every ref marked `service = "Hoarder"`:
//!   the values stay in the keychain under the old service until the
//!   first time each secret is used, when `store::fetch_secret` moves it
//!   (so any keychain prompt that causes is in front of the user, never
//!   at daemon startup).
//! - `config.json` goes through `config::parse` (clamped, dropped keys
//!   gone, new keys at their defaults). Its `autostart_path` names the old
//!   binary and must not steer the new LaunchAgent, so `autostart` /
//!   `autostart_path` come from a `~/.pluck/config.json` that already
//!   exists (`pluck daemon install` writes one before the first daemon
//!   start), else `autostart` is kept and the path cleared.
//! - `~/.hoarder` is left in place; the marker records when and what.
//!
//! A legacy file that cannot be read is skipped (and named in the log and
//! the marker); the rest still moves. `~/.hoarder` is untouched apart
//! from the marker, so a skipped file can still be recovered by hand.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::Deserialize;

use crate::brand::{self, legacy};
use crate::config::{self, Config};
use crate::crypto;
use crate::paths;
use crate::secrets::{self, SecretRef};
use crate::store::{ITEMS_FILE, Item, Kind};

/// Written into the legacy data dir once its contents have been moved.
pub const MARKER_FILE: &str = "MIGRATED-TO-PLUCK";
const LEGACY_PERMANENT: &str = "permanent.json";
const LEGACY_HISTORY: &str = "history.json";

/// What one migration moved.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub items: usize,
    pub pinned: usize,
    pub secrets: usize,
    pub blobs: usize,
    pub config: bool,
    /// `.key` was copied (false: the new dir had its own key, and files
    /// were re-encrypted with it).
    pub key_copied: bool,
    /// Legacy files that could not be read (`name: why`).
    pub skipped: Vec<String>,
}

/// Run the migration for the real data dirs and log the outcome. A
/// scratch daemon (`$PLUCK_HOME`) is never seeded with the user's data.
pub fn run(key: Option<[u8; 32]>) {
    if paths::home_overridden() {
        return;
    }
    if key.is_none() {
        // No store key (no Keychain): never seed a key file instead.
        return;
    }
    let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) else {
        return;
    };
    let Some(new_dir) = paths::dir() else {
        return;
    };
    let old_dir = home.join(legacy::DATA_DIR);
    match migrate_dir(&old_dir, &new_dir, &now_stamp(), key) {
        Ok(None) => {}
        Ok(Some(r)) => {
            say!(
                "migrate: {} → {}: {} items ({} pinned), {} secrets (values move from keychain \
                 service {:?} to {:?} on first use), {} image blobs, config.json {}, key {}",
                old_dir.display(),
                new_dir.display(),
                r.items,
                r.pinned,
                r.secrets,
                legacy::KEYCHAIN_SERVICE,
                brand::KEYCHAIN_SERVICE,
                r.blobs,
                if r.config { "converted" } else { "not present" },
                if r.key_copied {
                    "copied"
                } else {
                    "kept (files re-encrypted)"
                }
            );
            for s in &r.skipped {
                say!("migrate: SKIPPED {s}; it is still in {}", old_dir.display());
            }
            say!(
                "migrate: {} left in place (marker {MARKER_FILE})",
                old_dir.display()
            );
        }
        Err(e) => say!(
            "migrate: {} → {} failed: {e}; starting without the old data (it is untouched)",
            old_dir.display(),
            new_dir.display()
        ),
    }
}

/// Local time for the marker file.
fn now_stamp() -> String {
    #[cfg(target_os = "macos")]
    {
        crate::log::timestamp()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        format!("unix time {secs}")
    }
}

/// Move `old`'s data into `new` (see the module docs). Ok(None) when there
/// is nothing to do. `when` goes into the marker. `given`: the new dir's
/// key (the Keychain's); None reads or makes `new/.key` (tests).
pub fn migrate_dir(
    old: &Path,
    new: &Path,
    when: &str,
    given: Option<[u8; 32]>,
) -> Result<Option<Report>, String> {
    if new.join(ITEMS_FILE).exists() || !old.is_dir() || old.join(MARKER_FILE).exists() {
        return Ok(None);
    }
    fs::create_dir_all(new).map_err(|e| format!("{}: {e}", new.display()))?;
    let mut report = Report::default();

    // Keys first: everything below is written with `new_key`.
    let old_key = read_key(&old.join(crypto::KEY_FILE));
    let new_key_path = new.join(crypto::KEY_FILE);
    let new_key = match given.or_else(|| read_key(&new_key_path)) {
        Some(k) => k,
        None => {
            let k = old_key.unwrap_or_else(crypto::random_key);
            paths::atomic_write(&new_key_path, crypto::key_file_text(&k).as_bytes())
                .map_err(|e| format!("{}: {e}", new_key_path.display()))?;
            report.key_copied = old_key.is_some();
            k
        }
    };
    let decrypt = |bytes: &[u8]| old_key.and_then(|k| crypto::decrypt_with(&k, bytes));
    let encrypt = |plain: &[u8]| {
        crypto::encrypt_with(&new_key, plain).ok_or_else(|| "encrypt failed".to_string())
    };

    // Items.
    let items = legacy_items(old, &decrypt, &mut report.skipped);
    report.items = items.len();
    report.pinned = items.iter().filter(|i| i.pinned).count();
    let json = serde_json::to_vec(&items).map_err(|e| format!("serialize items: {e}"))?;
    write(&new.join(ITEMS_FILE), &encrypt(&json)?)?;

    // Image blobs: verbatim with the same key, re-encrypted otherwise.
    let old_blobs = old.join(paths::BLOBS_DIR);
    if old_blobs.is_dir() {
        let new_blobs = new.join(paths::BLOBS_DIR);
        fs::create_dir_all(&new_blobs).map_err(|e| format!("{}: {e}", new_blobs.display()))?;
        let entries =
            fs::read_dir(&old_blobs).map_err(|e| format!("{}: {e}", old_blobs.display()))?;
        for e in entries.flatten() {
            let to = new_blobs.join(e.file_name());
            if to.exists() || !e.path().is_file() {
                continue;
            }
            let name = format!("{}/{}", paths::BLOBS_DIR, e.file_name().to_string_lossy());
            let Ok(bytes) = fs::read(e.path()) else {
                report.skipped.push(format!("{name}: unreadable"));
                continue;
            };
            let out = if old_key == Some(new_key) {
                bytes
            } else {
                match decrypt(&bytes) {
                    Some(png) => encrypt(&png)?,
                    None => {
                        report.skipped.push(format!("{name}: does not decrypt"));
                        continue;
                    }
                }
            };
            write(&to, &out)?;
            report.blobs += 1;
        }
    }

    // Secrets: refs only; the values move lazily (module docs).
    let old_secrets = old.join(secrets::METADATA_FILE);
    if old_secrets.exists() {
        match read_json::<Vec<SecretRef>>(&old_secrets, &decrypt) {
            Ok(mut refs) => {
                let new_secrets = new.join(secrets::METADATA_FILE);
                // A ref the new dir already has (by id) wins.
                let mut have: Vec<SecretRef> = if new_secrets.exists() {
                    read_json(&new_secrets, &|b| crypto::decrypt_with(&new_key, b))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let ids: HashSet<u64> = have.iter().map(|r| r.id).collect();
                refs.retain(|r| !ids.contains(&r.id));
                for r in &mut refs {
                    r.service
                        .get_or_insert_with(|| legacy::KEYCHAIN_SERVICE.to_string());
                }
                report.secrets = refs.len();
                have.extend(refs);
                let json =
                    serde_json::to_vec(&have).map_err(|e| format!("serialize secrets: {e}"))?;
                write(&new_secrets, &encrypt(&json)?)?;
            }
            Err(e) => report
                .skipped
                .push(format!("{}: {e}", secrets::METADATA_FILE)),
        }
    }

    // Config.
    let old_config = old.join(config::FILE);
    if old_config.exists() {
        let new_config = new.join(config::FILE);
        let existing = fs::read_to_string(&new_config)
            .ok()
            .and_then(|s| config::parse(&s))
            .map(|(c, _)| c);
        match fs::read_to_string(&old_config)
            .ok()
            .and_then(|s| config::parse(&s))
        {
            Some((cfg, _)) => {
                let cfg = carry_config(cfg, existing.as_ref());
                config::save_to(&new_config, &cfg)
                    .map_err(|e| format!("{}: {e}", new_config.display()))?;
                report.config = true;
            }
            None => report
                .skipped
                .push(format!("{}: not a readable config", config::FILE)),
        }
    }

    // Last: the marker, so a failure above retries on the next start.
    let mut marker = format!(
        "Migrated to {} by {} {} on {when}.\n\
         items: {} ({} pinned), secrets: {}, image blobs: {}, config.json: {}\n\
         Secret values move from keychain service {:?} to {:?} the first time each is used.\n\
         This directory is no longer read; delete it once you are happy (scripts/uninstall.sh --purge does).\n",
        new.display(),
        brand::APP_NAME,
        env!("CARGO_PKG_VERSION"),
        report.items,
        report.pinned,
        report.secrets,
        report.blobs,
        if report.config { "converted" } else { "none" },
        legacy::KEYCHAIN_SERVICE,
        brand::KEYCHAIN_SERVICE,
    );
    for s in &report.skipped {
        marker.push_str(&format!("skipped (still here): {s}\n"));
    }
    write(&old.join(MARKER_FILE), marker.as_bytes())?;
    Ok(Some(report))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    paths::atomic_write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_key(path: &Path) -> Option<[u8; 32]> {
    crypto::parse_key(&fs::read_to_string(path).ok()?)
}

/// An encrypted (or pre-encryption plaintext) JSON file.
fn read_json<T: for<'de> Deserialize<'de>>(
    path: &Path,
    decrypt: &dyn Fn(&[u8]) -> Option<Vec<u8>>,
) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let plain = match decrypt(&bytes) {
        Some(p) => p,
        None if !crypto::has_magic(&bytes) => bytes,
        None => return Err("does not decrypt with the old key".into()),
    };
    serde_json::from_slice(&plain).map_err(|e| format!("not the expected JSON ({e})"))
}

/// A pre-2.7 `history.json` / `permanent.json` entry.
#[derive(Deserialize)]
struct LegacyEntry {
    id: u64,
    text: String,
    captured_at: SystemTime,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    slot: Option<u8>,
}

/// The items in legacy dir `old`: its `items.json` (2.7+) when present,
/// else `permanent.json` (pinned, first) then `history.json` (newest
/// first), skipping duplicate ids. Unreadable files are recorded in
/// `skipped`.
pub fn legacy_items(
    old: &Path,
    decrypt: &dyn Fn(&[u8]) -> Option<Vec<u8>>,
    skipped: &mut Vec<String>,
) -> Vec<Item> {
    let items_p = old.join(ITEMS_FILE);
    if items_p.exists() {
        return match read_json::<Vec<Item>>(&items_p, decrypt) {
            Ok(items) => items,
            Err(e) => {
                skipped.push(format!("{ITEMS_FILE}: {e}"));
                Vec::new()
            }
        };
    }
    let mut read = |name: &str| -> Vec<LegacyEntry> {
        let p: PathBuf = old.join(name);
        if !p.exists() {
            return Vec::new();
        }
        read_json(&p, decrypt).unwrap_or_else(|e| {
            skipped.push(format!("{name}: {e}"));
            Vec::new()
        })
    };
    let perm = read(LEGACY_PERMANENT);
    let hist = read(LEGACY_HISTORY);
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for (entries, pinned) in [(perm, true), (hist, false)] {
        for e in entries {
            if !seen.insert(e.id) {
                continue;
            }
            items.push(Item {
                id: e.id,
                kind: Kind::Text(Arc::from(e.text)),
                captured_at: e.captured_at,
                label: e.label,
                slot: e.slot,
                pinned,
            });
        }
    }
    items
}

/// The legacy config with this app's launch-at-login state (see the
/// module docs).
fn carry_config(mut cfg: Config, existing: Option<&Config>) -> Config {
    match existing {
        Some(e) => {
            cfg.autostart = e.autostart;
            cfg.autostart_path = e.autostart_path.clone();
        }
        None => cfg.autostart_path = String::new(),
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD_KEY: [u8; 32] = [9u8; 32];

    fn enc(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
        crypto::encrypt_with(key, plain).unwrap()
    }

    fn dec(key: &[u8; 32], path: &Path) -> Vec<u8> {
        crypto::decrypt_with(key, &fs::read(path).unwrap()).expect("decrypts")
    }

    fn entry(id: u64, text: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "text": text,
            "captured_at": {"secs_since_epoch": 1_700_000_000 + id, "nanos_since_epoch": 0},
            "label": if id == 9 { serde_json::json!("named") } else { serde_json::Value::Null },
            "slot": if id == 9 { serde_json::json!(2) } else { serde_json::Value::Null },
        })
    }

    /// A 2.5-era data dir: .key, encrypted history (3) + permanent (1),
    /// one secret ref, a config with the corner-popup keys and the old
    /// binary as the login item.
    fn legacy_fixture(old: &Path) {
        fs::create_dir_all(old).unwrap();
        fs::write(old.join(crypto::KEY_FILE), crypto::key_file_text(&OLD_KEY)).unwrap();
        let permanent = serde_json::to_vec(&vec![entry(9, "pinned one")]).unwrap();
        let history = serde_json::to_vec(&vec![
            entry(3, "newest"),
            entry(2, "middle"),
            entry(1, "oldest"),
        ])
        .unwrap();
        fs::write(old.join(LEGACY_PERMANENT), enc(&OLD_KEY, &permanent)).unwrap();
        fs::write(old.join(LEGACY_HISTORY), enc(&OLD_KEY, &history)).unwrap();
        let secret = serde_json::json!([{
            "id": 12,
            "label": "token",
            "created_at": {"secs_since_epoch": 1_700_000_100, "nanos_since_epoch": 0},
            "slot": null,
        }]);
        fs::write(
            old.join(secrets::METADATA_FILE),
            enc(&OLD_KEY, &serde_json::to_vec(&secret).unwrap()),
        )
        .unwrap();
        fs::write(
            old.join(config::FILE),
            r#"{
  "popup_width": 360,
  "popup_height": 200,
  "margin_top": 36,
  "margin_right": 8,
  "history_size": 100,
  "autostart": true,
  "toggle_hotkey": "Ctrl+Shift+v",
  "quit_hotkey": "Ctrl+Shift+q",
  "autostart_path": "/Applications/Old.app/Contents/MacOS/old"
}"#,
        )
        .unwrap();
    }

    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn with_the_keychain_key_given_no_key_file_is_written() {
        let root = paths::test_dir("migrate-given");
        let (old, new) = (root.join("old"), root.join("new"));
        legacy_fixture(&old);
        let kc = [3u8; 32];
        let r = migrate_dir(&old, &new, "now", Some(kc))
            .unwrap()
            .expect("migrated");
        assert_eq!(r.items, 4);
        assert!(!r.key_copied);
        assert!(
            !new.join(crypto::KEY_FILE).exists(),
            "no .key in the new dir"
        );
        let items: Vec<Item> = serde_json::from_slice(&dec(&kc, &new.join(ITEMS_FILE))).unwrap();
        assert_eq!(items.len(), 4);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_legacy_dir_moves_over_and_a_second_run_is_a_noop() {
        let root = paths::test_dir("migrate-full");
        let (old, new) = (root.join("old"), root.join("new"));
        legacy_fixture(&old);
        let before = snapshot(&old);

        let r = migrate_dir(&old, &new, "2026-10-24 10:00:00.000", None)
            .unwrap()
            .expect("migrated");
        assert_eq!((r.items, r.pinned, r.secrets, r.blobs), (4, 1, 1, 0));
        assert!(r.config && r.key_copied);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);

        // The key is the same, so everything decrypts with it.
        assert_eq!(
            read_key(&new.join(crypto::KEY_FILE)),
            Some(OLD_KEY),
            "key copied"
        );
        let items: Vec<Item> =
            serde_json::from_slice(&dec(&OLD_KEY, &new.join(ITEMS_FILE))).unwrap();
        let texts: Vec<&str> = items.iter().filter_map(|i| i.kind.as_text()).collect();
        assert_eq!(texts, ["pinned one", "newest", "middle", "oldest"]);
        assert_eq!(
            items.iter().map(|i| i.pinned).collect::<Vec<_>>(),
            [true, false, false, false]
        );
        assert_eq!(items[0].label.as_deref(), Some("named"));
        assert_eq!(items[0].slot, Some(2));
        assert_eq!(items[1].id, 3);

        let refs: Vec<SecretRef> =
            serde_json::from_slice(&dec(&OLD_KEY, &new.join(secrets::METADATA_FILE))).unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].id, 12);
        assert_eq!(refs[0].service.as_deref(), Some(legacy::KEYCHAIN_SERVICE));

        let cfg_text = fs::read_to_string(new.join(config::FILE)).unwrap();
        for k in ["popup_width", "popup_height", "margin_top", "quit_hotkey"] {
            assert!(!cfg_text.contains(k), "{k} survived: {cfg_text}");
        }
        let (cfg, rewrite) = config::parse(&cfg_text).unwrap();
        assert!(!rewrite, "the written config is already clean");
        assert!(cfg.paste_on_select, "a missing key takes the new default");
        assert_eq!(cfg.history_size, 100);
        assert!(cfg.autostart, "launch at login carries over");
        assert_eq!(cfg.autostart_path, "", "the old binary must not be kept");

        // ~/.hoarder is untouched apart from the marker.
        let marker = fs::read_to_string(old.join(MARKER_FILE)).unwrap();
        assert!(marker.contains("2026-10-24 10:00:00.000"), "{marker}");
        assert!(marker.contains("items: 4 (1 pinned)"), "{marker}");
        let after: Vec<_> = snapshot(&old)
            .into_iter()
            .filter(|(n, _)| n != MARKER_FILE)
            .collect();
        assert_eq!(after, before, "legacy files left as they were");

        // Second run: nothing to do, nothing rewritten.
        let new_before = snapshot(&new);
        assert_eq!(migrate_dir(&old, &new, "later", None).unwrap(), None);
        assert_eq!(snapshot(&new), new_before);
        // Even with items.json gone, the marker stops a re-import.
        fs::remove_file(new.join(ITEMS_FILE)).unwrap();
        assert_eq!(migrate_dir(&old, &new, "later", None).unwrap(), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_single_list_layout_and_blobs_move_into_a_dir_with_its_own_key() {
        let root = paths::test_dir("migrate-items");
        let (old, new) = (root.join("old"), root.join("new"));
        fs::create_dir_all(old.join(paths::BLOBS_DIR)).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join(crypto::KEY_FILE), crypto::key_file_text(&OLD_KEY)).unwrap();
        // `pluck daemon install` ran first: a key and a config already exist.
        let new_key = [4u8; 32];
        fs::write(new.join(crypto::KEY_FILE), crypto::key_file_text(&new_key)).unwrap();
        let installed = Config {
            autostart: true,
            autostart_path: "/Applications/New.app/Contents/MacOS/new".into(),
            ..Config::default()
        };
        config::save_to(&new.join(config::FILE), &installed).unwrap();
        fs::write(
            old.join(config::FILE),
            r#"{"autostart": false, "history_size": 7}"#,
        )
        .unwrap();

        let png = b"\x89PNG fake image bytes".to_vec();
        let items = vec![
            Item {
                id: 7,
                kind: Kind::Image {
                    w: 2,
                    h: 1,
                    png: PathBuf::from("blobs/7.png"),
                    len: png.len() as u64,
                    hash: 1,
                },
                captured_at: SystemTime::UNIX_EPOCH,
                label: None,
                slot: None,
                pinned: true,
            },
            Item {
                id: 8,
                kind: Kind::Files(vec!["/tmp/a".into()]),
                captured_at: SystemTime::UNIX_EPOCH,
                label: Some("f".into()),
                slot: None,
                pinned: false,
            },
        ];
        fs::write(
            old.join(ITEMS_FILE),
            enc(&OLD_KEY, &serde_json::to_vec(&items).unwrap()),
        )
        .unwrap();
        fs::write(old.join("blobs/7.png"), enc(&OLD_KEY, &png)).unwrap();
        // The old pair is ignored when items.json exists.
        fs::write(old.join(LEGACY_HISTORY), b"[]").unwrap();

        let r = migrate_dir(&old, &new, "now", None)
            .unwrap()
            .expect("migrated");
        assert_eq!((r.items, r.pinned, r.blobs, r.secrets), (2, 1, 1, 0));
        assert!(!r.key_copied, "the existing key is kept");
        assert_eq!(read_key(&new.join(crypto::KEY_FILE)), Some(new_key));
        let back: Vec<Item> =
            serde_json::from_slice(&dec(&new_key, &new.join(ITEMS_FILE))).unwrap();
        assert_eq!(back, items);
        assert_eq!(dec(&new_key, &new.join("blobs/7.png")), png, "re-encrypted");

        let (cfg, _) = config::parse(&fs::read_to_string(new.join(config::FILE)).unwrap()).unwrap();
        assert_eq!(cfg.history_size, 7, "the old settings win");
        assert!(
            cfg.autostart,
            "…but launch at login is the installed agent's"
        );
        assert_eq!(cfg.autostart_path, installed.autostart_path);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unreadable_file_is_skipped_and_the_rest_moves() {
        let root = paths::test_dir("migrate-corrupt");
        let (old, new) = (root.join("old"), root.join("new"));
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(crypto::KEY_FILE), crypto::key_file_text(&OLD_KEY)).unwrap();
        // Encrypted with another key: has the magic, does not decrypt.
        fs::write(old.join(LEGACY_HISTORY), enc(&[1u8; 32], b"[]")).unwrap();
        // Pre-encryption plaintext permanent.json still converts.
        fs::write(
            old.join(LEGACY_PERMANENT),
            br#"[{"id":4,"text":"plain","captured_at":{"secs_since_epoch":1,"nanos_since_epoch":0}}]"#,
        )
        .unwrap();
        let r = migrate_dir(&old, &new, "now", None)
            .unwrap()
            .expect("migrated");
        assert_eq!((r.items, r.pinned), (1, 1));
        assert_eq!(r.skipped.len(), 1);
        assert!(r.skipped[0].starts_with(LEGACY_HISTORY), "{:?}", r.skipped);
        assert!(old.join(LEGACY_HISTORY).exists(), "unreadable file kept");
        assert!(
            fs::read_to_string(old.join(MARKER_FILE))
                .unwrap()
                .contains("skipped (still here): history.json")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_happens_without_a_legacy_dir() {
        let root = paths::test_dir("migrate-none");
        let (old, new) = (root.join("old"), root.join("new"));
        assert_eq!(migrate_dir(&old, &new, "now", None).unwrap(), None);
        assert!(!new.exists(), "no data dir created");
        let _ = fs::remove_dir_all(&root);
    }
}
