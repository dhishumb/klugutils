//! `kludge config bundle export | import` - every config document, every
//! overlay, every profile (both parts, secrets included) and, with
//! `--http`, the HTTP collections, in ONE TOML file, to move a setup
//! between machines.
//!
//! The file is plain TOML (see [`Bundle`]): `kludge_bundle = 1`, a
//! `[docs]` table of document name -> its TOML text (multi-line
//! strings), `[[profiles]]` with `[[profiles.http]]` / `[[profiles.env]]`
//! var tables (`key`, `value`, `secret`), and an optional `[http]` table
//! of collection name -> its JSON. Cookie jars are not exported (session
//! state, not setup).
//!
//! Import validates **everything** first (each document with its real
//! parser, profile names, var keys, collection JSON); one bad entry
//! refuses the whole bundle and names it (`document `config`: line 4:
//! ...`), nothing saved. Then:
//!
//! - `--merge` (default): a document in the bundle replaces the stored
//!   one (history kept); documents not in the bundle are left alone.
//!   Profiles merge key by key per part (the bundle's value and secret
//!   flag win; local keys the bundle lacks stay). Collections are added
//!   or replaced by name.
//! - `--replace`: as merge, and whatever the bundle does not have is
//!   removed - documents (their text goes to history), profiles (to
//!   history), and collections, but only when the bundle has an `[http]`
//!   table at all. A replaced profile's vars are the bundle's, in order.
//!
//! `--only config|profiles|http` limits both validation and writes to one
//! part. Shared by the CLI's no-server path and the server's
//! `ClientMsg::BundleImport` (which reloads the config after).

use std::collections::BTreeMap;

use kludge_storage::{
    ConfigStore, EnvProfile, EnvStore, EnvVar, KvHandle, Section, is_valid_doc, is_valid_key,
    is_valid_profile_name,
};
use serde::{Deserialize, Serialize};

/// The bundle format version this build writes and reads.
pub(crate) const BUNDLE_VERSION: u32 = 1;

/// The file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Bundle {
    pub kludge_bundle: u32,
    /// Document name (`config`, `keymaps`, `debug`, `rules`,
    /// `profile:<name>`) -> its TOML text.
    #[serde(default)]
    pub docs: BTreeMap<String, String>,
    #[serde(default)]
    pub profiles: Vec<BundleProfile>,
    /// Collection name -> its JSON; present only with `--http`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<BTreeMap<String, String>>,
}

/// One profile: both parts, in order, secret flags kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct BundleProfile {
    pub name: String,
    #[serde(default)]
    pub http: Vec<EnvVar>,
    #[serde(default)]
    pub env: Vec<EnvVar>,
}

/// Which part `--only` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Config,
    Profiles,
    Http,
}

impl Part {
    /// `config` / `profiles` / `http`.
    pub(crate) fn parse(s: &str) -> Option<Part> {
        match s {
            "config" => Some(Part::Config),
            "profiles" => Some(Part::Profiles),
            "http" => Some(Part::Http),
            _ => None,
        }
    }
}

/// How to import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportOpts {
    /// `--replace`: remove what the bundle lacks. Default merge.
    pub replace: bool,
    pub only: Option<Part>,
}

impl ImportOpts {
    fn wants(&self, p: Part) -> bool {
        self.only.is_none_or(|o| o == p)
    }

    /// From the wire's `mode` / `only` strings.
    pub(crate) fn from_wire(mode: &str, only: Option<&str>) -> Result<Self, String> {
        let replace = match mode {
            "merge" => false,
            "replace" => true,
            m => return Err(format!("unknown bundle mode `{m}` (merge or replace)")),
        };
        let only =
            match only {
                None => None,
                Some(s) => Some(Part::parse(s).ok_or_else(|| {
                    format!("unknown bundle part `{s}` (config, profiles or http)")
                })?),
            };
        Ok(Self { replace, only })
    }
}

/// What an import did.
#[derive(Clone, Debug, Default)]
pub(crate) struct Outcome {
    pub lines: Vec<String>,
    /// A config document was saved or removed: the config must reload.
    pub docs_changed: bool,
}

fn locate(text: &str, msg: &str) -> String {
    #[cfg(feature = "tab-settings")]
    {
        kludge_tab_settings::grid::locate_error(text, msg)
    }
    #[cfg(not(feature = "tab-settings"))]
    {
        let _ = text;
        msg.to_string()
    }
}

/// The bundle of everything in `kv` as TOML text, with the header
/// comment (it holds secrets: it says so). `http` adds the collections.
pub(crate) fn export(kv: &KvHandle, http: bool) -> Result<String, String> {
    let docs: BTreeMap<String, String> = ConfigStore::new(kv.clone())
        .load_all()?
        .into_iter()
        .collect();
    let profiles = EnvStore::new(kv.clone())
        .load_all()?
        .into_iter()
        .map(|p| BundleProfile {
            name: p.name,
            http: p.http,
            env: p.env,
        })
        .collect();
    let http = if http { Some(collections(kv)?) } else { None };
    let b = Bundle {
        kludge_bundle: BUNDLE_VERSION,
        docs,
        profiles,
        http,
    };
    let body = toml::to_string_pretty(&b).map_err(|e| format!("bundle: {e}"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok(format!(
        "# kludge config bundle - `kludge config bundle import <file>` restores it.\n\
         # Written {} UTC by kludge {}: {} document(s), {} profile(s){}.\n\
         # WARNING: every profile's values are in this file IN PLAIN TEXT,\n\
         # secrets included (tokens, passwords). Keep it private.\n\n{body}",
        crate::config_cmd::format_utc(now),
        env!("CARGO_PKG_VERSION"),
        b.docs.len(),
        b.profiles.len(),
        b.http
            .as_ref()
            .map(|h| format!(", {} HTTP collection(s)", h.len()))
            .unwrap_or_default(),
    ))
}

#[cfg(feature = "tab-http")]
fn collections(kv: &KvHandle) -> Result<BTreeMap<String, String>, String> {
    Ok(kludge_tab_http::import::collections_json(&**kv)?
        .into_iter()
        .collect())
}

#[cfg(not(feature = "tab-http"))]
fn collections(_: &KvHandle) -> Result<BTreeMap<String, String>, String> {
    Err("this kludge was built without the HTTP tab (feature tab-http): no --http".into())
}

/// Parse and check a bundle's text: the format, then every entry the
/// import would write (`opts.only` limits which). The first bad one is
/// the error, named.
pub(crate) fn parse_checked(text: &str, opts: &ImportOpts) -> Result<Bundle, String> {
    let b: Bundle = toml::from_str(text).map_err(|e| {
        format!(
            "not a kludge bundle: {}",
            e.to_string().lines().next().unwrap_or_default()
        )
    })?;
    if b.kludge_bundle != BUNDLE_VERSION {
        return Err(format!(
            "bundle format {} - this kludge reads format {BUNDLE_VERSION}",
            b.kludge_bundle
        ));
    }
    if opts.wants(Part::Config) {
        for (name, doc) in &b.docs {
            if !is_valid_doc(name) {
                return Err(format!(
                    "unknown document `{name}` (config, keymaps, debug, rules or profile:<name>)"
                ));
            }
            crate::config_hub::validate(name, doc)
                .map_err(|e| format!("document `{name}`: {}", locate(doc, &e)))?;
        }
    }
    if opts.wants(Part::Profiles) {
        for p in &b.profiles {
            if !is_valid_profile_name(&p.name) {
                return Err(format!(
                    "bad profile name `{}` (letters, digits, - _ . only)",
                    p.name
                ));
            }
            for (s, vars) in [(Section::Http, &p.http), (Section::Env, &p.env)] {
                if let Some(v) = vars.iter().find(|v| !is_valid_key(&v.key)) {
                    return Err(format!(
                        "profile `{}` [{}]: bad key `{}`",
                        p.name,
                        s.label(),
                        v.key
                    ));
                }
            }
        }
    }
    if opts.only == Some(Part::Http) && b.http.is_none() {
        return Err("the bundle has no HTTP collections (export it with --http)".into());
    }
    if opts.wants(Part::Http)
        && let Some(h) = &b.http
    {
        check_collections(h)?;
    }
    Ok(b)
}

#[cfg(feature = "tab-http")]
fn check_collections(h: &BTreeMap<String, String>) -> Result<(), String> {
    for (name, json) in h {
        let c = kludge_tab_http::import::parse_collection_json(json)
            .map_err(|e| format!("collection `{name}`: {e}"))?;
        if c.name != *name {
            return Err(format!(
                "collection `{name}`: its JSON is named `{}`",
                c.name
            ));
        }
    }
    Ok(())
}

#[cfg(not(feature = "tab-http"))]
fn check_collections(_: &BTreeMap<String, String>) -> Result<(), String> {
    Ok(())
}

/// Import bundle `text` into `kv` (see the module doc for the rules).
/// Nothing is written unless every entry checks out.
pub(crate) fn import(kv: &KvHandle, text: &str, opts: &ImportOpts) -> Result<Outcome, String> {
    let b = parse_checked(text, opts).map_err(|e| format!("bundle not imported: {e}"))?;
    let mut out = Outcome::default();
    let mut changed = 0usize;
    if opts.wants(Part::Config) {
        changed += import_docs(kv, &b, opts, &mut out)?;
    }
    if opts.wants(Part::Profiles) {
        changed += import_profiles(kv, &b, opts, &mut out.lines)?;
    }
    if opts.wants(Part::Http) {
        match &b.http {
            Some(h) => changed += import_collections(kv, h, opts, &mut out.lines)?,
            None if opts.only.is_none() => {
                out.lines.push(
                    "http: not in the bundle (export with --http); collections left alone".into(),
                );
            }
            None => {}
        }
    }
    out.lines.push(format!(
        "bundle: {changed} change(s) ({})",
        if opts.replace { "replace" } else { "merge" }
    ));
    Ok(out)
}

fn import_docs(
    kv: &KvHandle,
    b: &Bundle,
    opts: &ImportOpts,
    out: &mut Outcome,
) -> Result<usize, String> {
    let store = ConfigStore::new(kv.clone());
    let current = store.load_all()?;
    let mut n = 0;
    for (name, text) in &b.docs {
        match current.get(name) {
            Some(old) if old == text => out.lines.push(format!("{name}: unchanged")),
            Some(old) => {
                store.save(name, text)?;
                let (a, d) = line_delta(old, text);
                out.lines
                    .push(format!("{name}: replaced (+{a} -{d} lines)"));
                n += 1;
            }
            None => {
                store.save(name, text)?;
                out.lines
                    .push(format!("{name}: added ({} lines)", text.lines().count()));
                n += 1;
            }
        }
    }
    if opts.replace {
        let mut gone: Vec<&String> = current
            .keys()
            .filter(|k| !b.docs.contains_key(*k))
            .collect();
        gone.sort();
        for name in gone {
            store.remove(name)?;
            out.lines.push(format!(
                "{name}: removed (not in the bundle; kept in history)"
            ));
            n += 1;
        }
    }
    out.docs_changed = n > 0;
    Ok(n)
}

fn line_delta(from: &str, to: &str) -> (usize, usize) {
    let d = similar::TextDiff::from_lines(from, to);
    let (mut a, mut r) = (0, 0);
    for c in d.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => a += 1,
            similar::ChangeTag::Delete => r += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (a, r)
}

/// Merge `incoming` into `vars` key by key: the bundle's value and flag
/// win, new keys are appended. Returns `(added, changed, unchanged)`.
fn merge_part(vars: &mut Vec<EnvVar>, incoming: &[EnvVar]) -> (usize, usize, usize) {
    let (mut a, mut c, mut u) = (0, 0, 0);
    for v in incoming {
        match vars.iter_mut().find(|x| x.key == v.key) {
            // A placeholder in the bundle (a key never filled there) holds
            // no value: it never replaces the local var.
            Some(x) if x == v || v.placeholder => u += 1,
            Some(x) => {
                *x = v.clone();
                c += 1;
            }
            None => {
                vars.push(v.clone());
                a += 1;
            }
        }
    }
    (a, c, u)
}

fn import_profiles(
    kv: &KvHandle,
    b: &Bundle,
    opts: &ImportOpts,
    lines: &mut Vec<String>,
) -> Result<usize, String> {
    let store = EnvStore::new(kv.clone());
    let current = store.load_all()?;
    let mut n = 0;
    for bp in &b.profiles {
        let old = current.iter().find(|p| p.name == bp.name);
        let mut p = old.cloned().unwrap_or_else(|| EnvProfile::new(&bp.name));
        let note = if opts.replace || old.is_none() {
            p.http = bp.http.clone();
            p.env = bp.env.clone();
            let what = if old.is_none() { "added" } else { "replaced" };
            format!("{what} (http {}, env {})", p.http.len(), p.env.len())
        } else {
            let (ha, hc, hu) = merge_part(&mut p.http, &bp.http);
            let (ea, ec, eu) = merge_part(&mut p.env, &bp.env);
            format!("merged (http +{ha} ~{hc} ={hu}, env +{ea} ~{ec} ={eu})")
        };
        if old.is_some_and(|o| o.same_vars(&p)) {
            lines.push(format!("profile {}: unchanged", bp.name));
            continue;
        }
        store.save(&p)?;
        lines.push(format!("profile {}: {note}", bp.name));
        n += 1;
    }
    if opts.replace {
        for p in current
            .iter()
            .filter(|p| !b.profiles.iter().any(|bp| bp.name == p.name))
        {
            store.remove(&p.name)?;
            lines.push(format!(
                "profile {}: removed (not in the bundle; kept in history)",
                p.name
            ));
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(feature = "tab-http")]
fn import_collections(
    kv: &KvHandle,
    h: &BTreeMap<String, String>,
    opts: &ImportOpts,
    lines: &mut Vec<String>,
) -> Result<usize, String> {
    use kludge_tab_http::import as hi;
    let current: BTreeMap<String, String> = hi::collections_json(&**kv)?.into_iter().collect();
    let mut n = 0;
    for (name, json) in h {
        let c = hi::parse_collection_json(json)?;
        let same = current.get(name).is_some_and(|old| {
            serde_json::from_str::<serde_json::Value>(old).ok() == serde_json::to_value(&c).ok()
        });
        if same {
            lines.push(format!("collection {name}: unchanged"));
            continue;
        }
        let what = if current.contains_key(name) {
            "updated"
        } else {
            "added"
        };
        hi::put_collection(&**kv, &c)?;
        lines.push(format!(
            "collection {name}: {what} ({} request(s))",
            c.requests.len()
        ));
        n += 1;
    }
    if opts.replace {
        for name in current.keys().filter(|k| !h.contains_key(*k)) {
            hi::remove_collection(&**kv, name)?;
            lines.push(format!("collection {name}: removed (not in the bundle)"));
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(not(feature = "tab-http"))]
fn import_collections(
    _: &KvHandle,
    h: &BTreeMap<String, String>,
    _: &ImportOpts,
    lines: &mut Vec<String>,
) -> Result<usize, String> {
    lines.push(format!(
        "http: {} collection(s) skipped - this kludge was built without the HTTP tab",
        h.len()
    ));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(tag: &str) -> (KvHandle, std::path::PathBuf) {
        crate::config_hub::tests::temp_store(tag)
    }

    const CONFIG: &str = "# mine\n[editor]\ntab_width = 4 # four\n\n[[agents]]\nname = \"local\"\nkind = \"ollama\"\n";
    const KEYS: &str = "[global]\n\"F2\" = \"chat.focus\"\n";

    fn seed(kv: &KvHandle) {
        let c = ConfigStore::new(kv.clone());
        c.save("config", CONFIG).unwrap();
        c.save("keymaps", KEYS).unwrap();
        c.save("profile:work", "[editor]\ntab_width = 8\n").unwrap();
        let e = EnvStore::new(kv.clone());
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Http, "BASE_URL", "https://dev.invalid");
        dev.set(Section::Http, "API_TOKEN", "s3cr'et \"x\"\nline2");
        dev.set(Section::Env, "RUST_LOG", "debug");
        // A secret flag set by hand (the key doesn't look secret).
        dev.set(Section::Env, "PLAIN", "v");
        dev.env.last_mut().unwrap().secret = true;
        e.save(&dev).unwrap();
        e.save(&EnvProfile::new("qa")).unwrap();
    }

    fn docs(kv: &KvHandle) -> BTreeMap<String, String> {
        ConfigStore::new(kv.clone())
            .load_all()
            .unwrap()
            .into_iter()
            .collect()
    }

    fn profiles(kv: &KvHandle) -> Vec<(String, Vec<EnvVar>, Vec<EnvVar>)> {
        EnvStore::new(kv.clone())
            .load_all()
            .unwrap()
            .into_iter()
            .map(|p| (p.name, p.http, p.env))
            .collect()
    }

    /// Export -> import on an empty store gives the source back: every
    /// document byte for byte, every profile's parts in order with their
    /// secret flags (and the collections with --http).
    #[test]
    fn export_then_import_on_an_empty_store_equals_the_source() {
        let (src, d1) = kv("bundle-src");
        let (dst, d2) = kv("bundle-dst");
        seed(&src);
        #[cfg(feature = "tab-http")]
        {
            let c = kludge_tab_http::import::parse_collection_json(
                r#"{"name":"api","requests":[{"name":"ping","method":"GET","url":"http://x/ping"}]}"#,
            )
            .unwrap();
            kludge_tab_http::import::put_collection(&*src, &c).unwrap();
        }
        let text = export(&src, cfg!(feature = "tab-http")).unwrap();
        assert!(text.contains("IN PLAIN TEXT"), "{text}");
        assert!(text.contains("kludge_bundle = 1"), "{text}");
        let out = import(&dst, &text, &ImportOpts::default()).unwrap();
        assert!(out.docs_changed);
        assert_eq!(docs(&dst), docs(&src));
        assert_eq!(profiles(&dst), profiles(&src));
        #[cfg(feature = "tab-http")]
        assert_eq!(
            kludge_tab_http::import::collections_json(&*dst).unwrap(),
            kludge_tab_http::import::collections_json(&*src).unwrap()
        );
        // A second import is a no-op.
        let again = import(&dst, &text, &ImportOpts::default()).unwrap();
        assert!(!again.docs_changed);
        assert!(
            again
                .lines
                .last()
                .unwrap()
                .starts_with("bundle: 0 change(s)"),
            "{:?}",
            again.lines
        );
        let _ = std::fs::remove_dir_all(d1);
        let _ = std::fs::remove_dir_all(d2);
    }

    /// `--merge` keeps what the bundle lacks; `--replace` removes it.
    #[test]
    fn merge_keeps_local_keys_and_replace_removes_them() {
        let (src, d1) = kv("bundle-merge-src");
        let (dst, d2) = kv("bundle-merge-dst");
        seed(&src);
        let text = export(&src, false).unwrap();
        // Local state the bundle doesn't have.
        let c = ConfigStore::new(dst.clone());
        c.save("rules", "").unwrap();
        c.save("config", "[editor]\ntab_width = 2\n").unwrap();
        let e = EnvStore::new(dst.clone());
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Env, "LOCAL_ONLY", "1");
        dev.set(Section::Env, "RUST_LOG", "info");
        e.save(&dev).unwrap();
        e.save(&EnvProfile::new("mine")).unwrap();

        let out = import(&dst, &text, &ImportOpts::default()).unwrap();
        assert!(
            out.lines.iter().any(|l| l.starts_with("config: replaced")),
            "{:?}",
            out.lines
        );
        let dev = e.load("dev").unwrap().unwrap();
        assert_eq!(dev.get(Section::Env, "LOCAL_ONLY").unwrap().value, "1");
        assert_eq!(dev.get(Section::Env, "RUST_LOG").unwrap().value, "debug");
        assert!(dev.get(Section::Env, "PLAIN").unwrap().secret);
        assert!(
            e.load("mine").unwrap().is_some(),
            "merge keeps other profiles"
        );
        assert_eq!(c.load("rules").unwrap().as_deref(), Some(""));
        assert_eq!(c.load("config").unwrap().as_deref(), Some(CONFIG));
        assert_eq!(c.history("config").unwrap().len(), 1, "history kept");

        let opts = ImportOpts {
            replace: true,
            only: None,
        };
        let out = import(&dst, &text, &opts).unwrap();
        assert!(out.lines.iter().any(|l| l.starts_with("rules: removed")));
        assert_eq!(c.load("rules").unwrap(), None);
        assert_eq!(e.load("mine").unwrap(), None);
        let dev = e.load("dev").unwrap().unwrap();
        assert!(dev.get(Section::Env, "LOCAL_ONLY").is_none());
        assert_eq!(docs(&dst), docs(&src));
        assert_eq!(profiles(&dst), profiles(&src));
        let _ = std::fs::remove_dir_all(d1);
        let _ = std::fs::remove_dir_all(d2);
    }

    /// `--only profiles` writes profiles and nothing else.
    #[test]
    fn only_profiles_touches_nothing_else() {
        let (src, d1) = kv("bundle-only-src");
        let (dst, d2) = kv("bundle-only-dst");
        seed(&src);
        let text = export(&src, false).unwrap();
        let before_docs = dst.len(kludge_storage::DOCS_TABLE).unwrap();
        let opts = ImportOpts {
            replace: true,
            only: Some(Part::Profiles),
        };
        let out = import(&dst, &text, &opts).unwrap();
        assert!(!out.docs_changed);
        assert_eq!(dst.len(kludge_storage::DOCS_TABLE).unwrap(), before_docs);
        assert!(
            !dst.tables()
                .unwrap()
                .iter()
                .any(|t| t.starts_with("config/")),
            "no config table was even created: {:?}",
            dst.tables().unwrap()
        );
        assert_eq!(profiles(&dst), profiles(&src));
        // A bad document doesn't matter when it isn't imported.
        let bad = text.replace("tab_width = 4", "tab_width = \"x\"");
        assert!(import(&dst, &bad, &opts).is_ok());
        let _ = std::fs::remove_dir_all(d1);
        let _ = std::fs::remove_dir_all(d2);
    }

    /// One bad document refuses the whole bundle, naming the document
    /// and the line; nothing is written.
    #[test]
    fn a_bad_document_imports_nothing_and_names_it() {
        let (src, d1) = kv("bundle-bad-src");
        let (dst, d2) = kv("bundle-bad-dst");
        seed(&src);
        let text = export(&src, false).unwrap();
        let bad = text.replace("tab_width = 4", "tab_width = \"x\"");
        assert_ne!(bad, text);
        let err = import(&dst, &bad, &ImportOpts::default()).unwrap_err();
        assert!(err.contains("document `config`"), "{err}");
        #[cfg(feature = "tab-settings")]
        assert!(err.contains("line 3"), "{err}");
        assert!(docs(&dst).is_empty(), "no document written");
        assert!(profiles(&dst).is_empty(), "no profile written");

        let err = import(&dst, "kludge_bundle = 2\n", &ImportOpts::default()).unwrap_err();
        assert!(err.contains("format 2"), "{err}");
        let err = import(&dst, "not = [toml", &ImportOpts::default()).unwrap_err();
        assert!(err.contains("not a kludge bundle"), "{err}");
        let bad_key = text.replace("key = \"RUST_LOG\"", "key = \"RUST LOG\"");
        let err = import(&dst, &bad_key, &ImportOpts::default()).unwrap_err();
        assert!(err.contains("bad key `RUST LOG`"), "{err}");
        assert!(profiles(&dst).is_empty());
        let _ = std::fs::remove_dir_all(d1);
        let _ = std::fs::remove_dir_all(d2);
    }
}
