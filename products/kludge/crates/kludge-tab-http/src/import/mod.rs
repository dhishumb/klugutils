//! Collection import (Bruno folders, Postman v2.1, OpenAPI 3, Insomnia
//! v4, HAR 1.2) and the Bruno export (Postman / OpenAPI are `export/`): pure parsers into the tab's own model
//! ([`Collection`] / [`SavedRequest`]), plus the store step both the tab
//! and `kludge http import` use.
//!
//! A Bruno folder can be imported as a **link**: the collection keeps
//! the folder's path (`linked_path`) and every request its file
//! (`source_path`, relative to it) and content hash (`source_hash`).
//! A refresh re-reads the folder and [`merge_linked`] folds it into the
//! stored collection: a changed file updates its request (kludge-side
//! settings kept), a new file adds one, a gone file removes its request;
//! requests made in kludge (no `source_path`) are left alone. Nothing
//! here ever writes into a linked folder; [`bruno::export_folder`]
//! writes a *new* one.
//!
//! Bruno environments (`environments/<name>.bru`) go into the `http`
//! part of the same-named profile ([`merge_envs`]): keys the profile
//! already has are kept (the log says how many), so a secret filled in
//! kludge is never blanked by the file's empty one. A template
//! environment (`<base>.example` / `-example` / `_example`) is no
//! profile of its own: it fills the keys `<base>` lacks (empty values
//! too, so they show up to be filled in) and never overwrites one.

pub mod bruno;
pub mod curl_import;
mod curl_match;
pub use curl_match::{FLOW_TARGETS, Near, flow_literal, flow_target, flow_template_var};
pub mod har;
pub mod insomnia;
pub mod openapi;
pub mod postman;
pub mod url;

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use kludge_storage::{EnvProfile, EnvStore, EnvVar, KvStore, Section, is_valid_profile_name};

use crate::{Collection, KvPair, SavedRequest, TREE_COLLECTIONS};

pub use curl_import::{
    CurlDone, CurlError, CurlImportOpts, CurlImported, CurlPreview, EntryImported, PreviewBody,
    PreviewVar, curl_request, import_curl, import_curl_matched, is_curl_command, preview_curl,
};

/// Files larger than this are refused (a collection export, not a dump).
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

static COLLECTIONS_GEN: AtomicU64 = AtomicU64::new(0);

/// Bumped by every write of a collection row (the tab's own saves, an
/// import, a linked refresh); each session's HTTP tab compares it on
/// `poll` and re-reads the rows off-thread when another writer moved it.
pub fn collections_generation() -> u64 {
    COLLECTIONS_GEN.load(Ordering::Relaxed)
}

/// Bump [`collections_generation`], returning the new value.
pub(crate) fn bump_generation() -> u64 {
    COLLECTIONS_GEN.fetch_add(1, Ordering::Relaxed) + 1
}

/// What a path holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bruno,
    Postman,
    OpenApi,
    /// An Insomnia v4 export (`_type: export`).
    Insomnia,
    /// A HAR 1.2 file (`log.entries`).
    Har,
    /// A file holding one `curl` command (`kludge http import --curl`
    /// writes one): a request added to the `curl` collection.
    Curl,
}

impl Format {
    /// A short name for logs.
    pub fn label(self) -> &'static str {
        match self {
            Format::Bruno => "Bruno",
            Format::Postman => "Postman v2.1",
            Format::OpenApi => "OpenAPI 3",
            Format::Insomnia => "Insomnia v4",
            Format::Har => "HAR 1.2",
            Format::Curl => "curl",
        }
    }
}

/// One environment read from the source: plain vars and the names of
/// secret ones (Bruno keeps no value for those).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportedEnv {
    pub name: String,
    pub vars: Vec<(String, String)>,
    pub secrets: Vec<String>,
}

/// A parsed source.
#[derive(Clone, Default)]
pub struct Imported {
    pub collection: Collection,
    pub envs: Vec<ImportedEnv>,
    /// Log lines: skipped files, blocks not imported, and so on.
    pub notes: Vec<String>,
    /// Entries a kludge Postman export carried (`response`s marked
    /// `_kludge`, 8.1): `collection` empty and `request` the request's
    /// `folder/name` until the store step names the collection.
    pub entries: Vec<crate::entries::Entry>,
}

/// `+a ~u -d` of a linked refresh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshCounts {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

impl RefreshCounts {
    /// The status note: `refreshed <name>: +a ~u -d`.
    pub fn note(&self, name: &str) -> String {
        format!(
            "refreshed {name}: +{} ~{} -{}",
            self.added, self.updated, self.removed
        )
    }
}

/// What an import did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReport {
    /// The collection's name in kludge.
    pub collection: String,
    pub format: &'static str,
    pub requests: usize,
    pub folders: usize,
    pub linked: bool,
    /// `Some` when the path was already linked: the import refreshed it.
    pub refreshed: Option<RefreshCounts>,
    /// Profile merges and parser notes.
    pub lines: Vec<String>,
    /// 8.9: a file holding a flow endpoint's curl saved a flow (its name),
    /// no request.
    pub flow: Option<String>,
}

impl ImportReport {
    /// One line for a status bar or the CLI.
    pub fn summary(&self) -> String {
        if let Some(f) = &self.flow {
            return format!("imported flow {f} into {} (curl)", self.collection);
        }
        match self.refreshed {
            Some(c) => c.note(&self.collection),
            None => format!(
                "imported {} ({}): {} request(s), {} folder(s){}",
                self.collection,
                self.format,
                self.requests,
                self.folders,
                if self.linked { ", linked" } else { "" }
            ),
        }
    }
}

/// What `path` holds: a directory with `bruno.json` is Bruno, a JSON
/// file with `info.schema` is Postman, a file with `openapi:` (YAML) or
/// an `"openapi"` key (JSON) is OpenAPI, `_type: export` with
/// `resources` is Insomnia, `log.entries` is HAR.
pub fn detect(path: &Path) -> Result<Format, String> {
    if path.is_dir() {
        return if path.join("bruno.json").is_file() {
            Ok(Format::Bruno)
        } else {
            Err(format!(
                "{}: a folder without bruno.json (not a Bruno collection)",
                path.display()
            ))
        };
    }
    let text = read_text(path)?;
    detect_text(&text).ok_or_else(|| {
        format!(
            "{}: not a Postman v2.1 collection, an OpenAPI 3 document, an Insomnia v4 export, a HAR file or a curl command",
            path.display()
        )
    })
}

pub(crate) fn detect_text(text: &str) -> Option<Format> {
    let t = text.trim_start();
    let t1 = t.trim_start_matches("$ ");
    if t1.starts_with("curl ") || t1.starts_with("curl\t") || t1.starts_with("curl\\") {
        return Some(Format::Curl);
    }
    if t.starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(t).ok()?;
        if v.pointer("/info/schema").and_then(|s| s.as_str()).is_some() {
            return Some(Format::Postman);
        }
        if v.get("openapi").is_some() {
            return Some(Format::OpenApi);
        }
        if insomnia::detect(&v) {
            return Some(Format::Insomnia);
        }
        if har::detect(&v) {
            return Some(Format::Har);
        }
        return None;
    }
    t.lines()
        .any(|l| l.starts_with("openapi:"))
        .then_some(Format::OpenApi)
}

pub(crate) fn read_text(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{}: {} bytes is over the {} MB limit",
            path.display(),
            meta.len(),
            MAX_FILE_BYTES / (1024 * 1024)
        ));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse `path` in whichever format it is.
pub fn read(path: &Path) -> Result<(Format, Imported), String> {
    let format = detect(path)?;
    let imported = match format {
        Format::Bruno => bruno::read_folder(path)?,
        Format::Postman => postman::parse(&read_text(path)?)?,
        Format::OpenApi => openapi::parse(&read_text(path)?)?,
        Format::Insomnia => insomnia::parse(&read_text(path)?)?,
        Format::Har => {
            let mut imp = har::parse(&read_text(path)?)?;
            // A HAR with no page title is named after its file.
            if imp.collection.name == "har"
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                imp.collection.name = stem.to_string();
            }
            imp
        }
        Format::Curl => {
            let text = read_text(path)?;
            let parsed = crate::parse_curl(text.trim())
                .ok_or_else(|| format!("{}: not a curl command kludge reads", path.display()))?;
            Imported {
                collection: Collection {
                    name: CURL_COLLECTION.into(),
                    requests: vec![crate::curl::request_from(parsed)],
                    ..Collection::default()
                },
                ..Imported::default()
            }
        }
    };
    Ok((format, imported))
}

/// `name`, or `name (2)`, `name (3)`, ... - whichever `taken` lacks
/// (case-insensitive).
pub(crate) fn unique_name(name: &str, taken: &[String]) -> String {
    let base = if name.trim().is_empty() {
        "imported"
    } else {
        name.trim()
    };
    let clash = |n: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if !clash(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base} ({i})"))
        .find(|n| !clash(n))
        .unwrap_or_else(|| base.to_string())
}

/// The key a linked folder is remembered by: the canonical path when it
/// resolves, else the path as given.
pub(crate) fn link_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Parse `path` and store it: a new collection row (its name made unique
/// among the stored ones), the environments merged into profiles. With
/// `link` the path must be a Bruno folder; when a stored collection is
/// already linked to it, the import is a refresh of that one. Shared by
/// the tab (on its worker) and `kludge http import` (directly, or in the
/// server for `ClientMsg::HttpImport`).
pub fn import_into_store(
    kv: &std::sync::Arc<dyn KvStore>,
    path: &Path,
    link: bool,
) -> Result<ImportReport, String> {
    let (format, mut imp) = read(path)?;
    if link && format != Format::Bruno {
        return Err(format!(
            "only a Bruno folder can be linked ({} is {})",
            path.display(),
            format.label()
        ));
    }
    if format == Format::Curl {
        return add_curl_request(kv, imp, path);
    }
    let existing = crate::load_collections(&**kv);
    let mut lines = std::mem::take(&mut imp.notes);
    lines.extend(merge_envs(&EnvStore::new(kv.clone()), &imp.envs));

    let key = link.then(|| link_key(path));
    if let Some(key) = &key
        && let Some(old) = existing.iter().find(|c| &c.linked_path == key)
    {
        let (merged, counts) = merge_linked(old, imp.collection);
        save_row(&**kv, &merged)?;
        return Ok(ImportReport {
            collection: merged.name.clone(),
            format: format.label(),
            requests: merged.requests.len(),
            folders: merged.folders.len(),
            linked: true,
            refreshed: Some(counts),
            lines,
            flow: None,
        });
    }

    let mut c = imp.collection;
    match key {
        Some(k) => c.linked_path = k,
        None => {
            // A copy: file references would only mislead.
            c.linked_path.clear();
            for r in &mut c.requests {
                r.source_path.clear();
                r.source_hash.clear();
            }
        }
    }
    let taken: Vec<String> = existing.iter().map(|c| c.name.clone()).collect();
    c.name = unique_name(&c.name, &taken);
    c.normalize();
    save_row(&**kv, &c)?;
    // 8.1: a kludge Postman export's entries come back as entries.
    let mut saved = 0;
    for mut e in std::mem::take(&mut imp.entries) {
        e.collection = c.name.clone();
        e.request = e.request.map(|rel| format!("{}/{rel}", c.name));
        let name = e.name.clone();
        match crate::entries::save(&**kv, e, false) {
            Ok(_) => saved += 1,
            Err(why) => lines.push(format!("entry `{name}` skipped: {why}")),
        }
    }
    if saved > 0 {
        lines.push(format!("{saved} entr{} imported", if saved == 1 { "y" } else { "ies" }));
    }
    Ok(ImportReport {
        collection: c.name.clone(),
        format: format.label(),
        requests: c.requests.len(),
        folders: c.folders.len(),
        linked: link,
        refreshed: None,
        lines,
        flow: None,
    })
}

/// Where `kludge http import --curl` puts its requests.
pub const CURL_COLLECTION: &str = "curl";

/// A curl import from a file: its one request into the `curl` collection
/// (made when missing), named `METHOD /path` (made unique there) -
/// [`curl_import::place_request`] with the default options. The report
/// ends with how to save it as a flow instead (the CLI; the tab's path
/// form opens its curl form for such a file). 8.9: a flow endpoint's curl
/// ([`FLOW_TARGETS`]) is a flow instead, never a request
/// ([`import_curl_matched`]'s rule; a refusal saves nothing).
fn add_curl_request(
    kv: &std::sync::Arc<dyn KvStore>,
    imp: Imported,
    path: &Path,
) -> Result<ImportReport, String> {
    if imp
        .collection
        .requests
        .first()
        .is_some_and(|r| flow_literal(&r.url).is_some())
    {
        return add_curl_flow(kv, path);
    }
    let mut r = imp
        .collection
        .requests
        .into_iter()
        .next()
        .ok_or_else(|| "the curl command made no request".to_string())?;
    let dropped = curl_import::without_credentials(&mut r);
    let done = curl_import::place_request(kv, r, &CurlImportOpts::default())?;
    let mut lines = vec![format!(
        "request `{}` added to the {} collection",
        done.name, done.collection
    )];
    if !dropped.is_empty() {
        lines.push(format!(
            "left out {} (your presets and profiles supply credentials)",
            dropped.join(", ")
        ));
    }
    lines.push(format!(
        "to save it as a flow of a collection: kludge http import --curl - --collection <name> < {}",
        path.display()
    ));
    Ok(ImportReport {
        collection: done.collection.clone(),
        format: Format::Curl.label(),
        requests: 1,
        folders: 0,
        linked: false,
        refreshed: None,
        lines,
        flow: None,
    })
}

/// A file holding a flow endpoint's curl: the flow, as `kludge http import
/// --curl - < file` saves it (the default options: the one collection
/// with the flow's request, named after the id).
fn add_curl_flow(kv: &std::sync::Arc<dyn KvStore>, path: &Path) -> Result<ImportReport, String> {
    let text = read_text(path)?;
    let e = match import_curl_matched(kv, text.trim(), &CurlImportOpts::default(), false) {
        Ok(CurlDone::Entry(e)) => e,
        Ok(_) => return Err("the curl made no flow".into()),
        Err(e) if e.message().contains("--replace") => {
            return Err(format!(
                "{} - kludge http import --curl - --replace < {}",
                e.message(),
                path.display()
            ));
        }
        Err(e) => return Err(e.message().to_string()),
    };
    let mut lines = vec![format!(
        "flow `{}` saved to {} {}",
        e.entry.clone().unwrap_or_default(),
        e.collection,
        e.detail()
    )];
    if !e.dropped.is_empty() {
        lines.push(format!(
            "left out {} (credentials and the request's own headers)",
            e.dropped.join(", ")
        ));
    }
    Ok(ImportReport {
        collection: e.collection.clone(),
        format: Format::Curl.label(),
        requests: 0,
        folders: 0,
        linked: false,
        refreshed: None,
        lines,
        flow: e.entry,
    })
}

pub(crate) fn save_row(kv: &dyn KvStore, c: &Collection) -> Result<(), String> {
    let bytes = serde_json::to_vec(c).map_err(|e| e.to_string())?;
    kv.put(TREE_COLLECTIONS, c.name.as_bytes(), &bytes)
        .map_err(|e| e.to_string())?;
    let _ = kv.flush();
    bump_generation();
    Ok(())
}

/// Every stored collection as `(name, pretty JSON)`, by name - what
/// `kludge config bundle export --http` writes. Rows that don't decode
/// as a collection (legacy request rows) are left out.
pub fn collections_json(kv: &dyn KvStore) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for (_, v) in kv.iter(TREE_COLLECTIONS, 0, usize::MAX)? {
        let Ok(c) = serde_json::from_slice::<Collection>(&v) else {
            continue;
        };
        if c.name.is_empty() {
            continue;
        }
        let json = serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?;
        out.push((c.name, json));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Parse one collection's JSON (a bundle entry) without saving it.
/// Refuses an empty name.
pub fn parse_collection_json(json: &str) -> Result<Collection, String> {
    let mut c: Collection = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if c.name.is_empty() {
        return Err("collection has no name".into());
    }
    c.normalize();
    Ok(c)
}

/// The stored collection called `name`, as JSON, if any.
pub fn collection_json(kv: &dyn KvStore, name: &str) -> Result<Option<String>, String> {
    Ok(kv
        .get(TREE_COLLECTIONS, name.as_bytes())?
        .and_then(|v| serde_json::from_slice::<Collection>(&v).ok())
        .and_then(|c| serde_json::to_string_pretty(&c).ok()))
}

/// Save `c` (replacing a same-named collection); every session's HTTP
/// tab re-reads on its next poll.
pub fn put_collection(kv: &dyn KvStore, c: &Collection) -> Result<(), String> {
    save_row(kv, c)
}

/// Remove the collection called `name` (a no-op when there is none), and
/// its entries.
pub fn remove_collection(kv: &dyn KvStore, name: &str) -> Result<(), String> {
    kv.delete(TREE_COLLECTIONS, name.as_bytes())?;
    crate::entries::drop_collection(kv, name);
    bump_generation();
    Ok(())
}

/// The profile a template environment fills (`sandbox.example` ->
/// `sandbox`): the rule lives in `kludge-profiles`, where the store's
/// one-time fold of old template profiles uses it too.
pub use kludge_storage::template_base;

/// Merge imported environments into the `http` part of the same-named
/// profiles (created when missing). A key the profile already has is
/// kept, never overwritten; the returned lines count what was added and
/// what was kept. A template environment ([`template_base`]) merges into
/// its base profile the same way, after every ordinary one, so the real
/// environment's values land first.
pub fn merge_envs(store: &EnvStore, envs: &[ImportedEnv]) -> Vec<String> {
    let mut lines = Vec::new();
    // An imported file never sets kludge's connection keys (`_proxy`,
    // `_tls_verify`, the certificates...): a collection from elsewhere
    // must not quietly route a profile's sends through a proxy or turn
    // its certificate checks off. Named in a line, never imported.
    let envs: Vec<ImportedEnv> = envs
        .iter()
        .map(|e| {
            let is_conn = |k: &str| crate::conn::KEYS.iter().any(|c| c.eq_ignore_ascii_case(k));
            let mut skipped: Vec<String> = Vec::new();
            let mut e = e.clone();
            e.vars.retain(|(k, _)| !is_conn(k) || {
                skipped.push(k.clone());
                false
            });
            e.secrets.retain(|k| !is_conn(k) || {
                skipped.push(k.clone());
                false
            });
            if !skipped.is_empty() {
                lines.push(format!(
                    "environment `{}`: {} not imported (connection settings are set in the profile itself)",
                    e.name,
                    skipped.join(", ")
                ));
            }
            e
        })
        .collect();
    let (templates, plain): (Vec<&ImportedEnv>, Vec<&ImportedEnv>) =
        envs.iter().partition(|e| template_base(&e.name).is_some());
    for e in plain {
        if !is_valid_profile_name(&e.name) {
            lines.push(format!(
                "environment `{}` skipped: not a valid profile name (letters, digits, - _ .)",
                e.name
            ));
            continue;
        }
        let (mut p, created) = match store.load(&e.name) {
            Ok(Some(p)) => (p, false),
            // Names are case-insensitive: `QA` merges into `qa`.
            Ok(None) => (EnvProfile::new_seeded(&e.name), true),
            Err(err) => {
                lines.push(format!("environment `{}` skipped: {err}", e.name));
                continue;
            }
        };
        let (mut added, mut kept, mut differ) = (0usize, 0usize, 0usize);
        for (k, v) in &e.vars {
            match p.get(Section::Http, k) {
                // A placeholder (copied empty from another profile) is a
                // key waiting for a value: the environment's fills it.
                Some(have) if have.placeholder => {
                    p.set(Section::Http, k, v);
                    added += 1;
                }
                Some(have) => {
                    kept += 1;
                    if have.value != *v {
                        differ += 1;
                    }
                }
                None => {
                    p.http.push(EnvVar::new(k, v));
                    added += 1;
                }
            }
        }
        for k in &e.secrets {
            match p.get(Section::Http, k) {
                Some(_) => kept += 1,
                None => {
                    p.http.push(EnvVar {
                        key: k.clone(),
                        value: String::new(),
                        secret: true,
                        placeholder: false,
                    });
                    added += 1;
                }
            }
        }
        if (added > 0 || created)
            && let Err(err) = store.save(&p)
        {
            lines.push(format!("profile `{}` not saved: {err}", p.name));
            continue;
        }
        let mut line = format!(
            "profile `{}`{} [http]: +{added} new",
            p.name,
            if created { " (new)" } else { "" }
        );
        if kept > 0 {
            line.push_str(&format!(", {kept} kept (already set"));
            if differ > 0 {
                line.push_str(&format!(", {differ} with a different value"));
            }
            line.push(')');
        }
        lines.push(line);
    }
    for e in templates {
        let Some(base) = template_base(&e.name) else {
            continue;
        };
        lines.push(merge_template(store, &base, e));
    }
    lines
}

/// One template environment into profile `base` (created when missing):
/// the keys it lacks, with the template's values (empty included).
fn merge_template(store: &EnvStore, base: &str, e: &ImportedEnv) -> String {
    if !is_valid_profile_name(base) {
        return format!(
            "template environment `{}` skipped: `{base}` is not a valid profile name",
            e.name
        );
    }
    let (mut p, created) = match store.load(base) {
        Ok(Some(p)) => (p, false),
        Ok(None) => (EnvProfile::new_seeded(base), true),
        Err(err) => return format!("template environment `{}` skipped: {err}", e.name),
    };
    let (mut added, mut kept) = (0usize, 0usize);
    let pairs = e.vars.iter().map(|(k, v)| (k, v.as_str(), false));
    let secrets = e.secrets.iter().map(|k| (k, "", true));
    for (k, v, secret) in pairs.chain(secrets) {
        if p.get(Section::Http, k).is_some() {
            kept += 1;
        } else {
            p.http.push(EnvVar {
                key: k.clone(),
                value: v.to_string(),
                secret,
                placeholder: false,
            });
            added += 1;
        }
    }
    if (added > 0 || created)
        && let Err(err) = store.save(&p)
    {
        return format!("profile `{}` not saved: {err}", p.name);
    }
    let mut line = format!(
        "profile {}{} [http]: +{added} from {} (template)",
        p.name,
        if created { " (new)" } else { "" },
        e.name
    );
    if kept > 0 {
        line.push_str(&format!(", {kept} kept (already set)"));
    }
    line
}

/// Fold a fresh read of a linked folder into the stored collection `old`.
/// Existing requests keep their order: a file whose hash moved updates
/// its request (the name, method, URL, headers, params, body, auth and
/// scripts; the timeout / redirect settings and OAuth tokens stay), a
/// file that is gone removes its request, and new files are appended.
/// Requests made in kludge (no `source_path`) are kept, as are the
/// collection's name and vars.
pub fn merge_linked(old: &Collection, fresh: Collection) -> (Collection, RefreshCounts) {
    let m = merge_sourced(&old.requests, fresh.requests);
    // What requests inherit comes from the folder's `collection.bru` /
    // `folder.bru` (the files are the source); the vars stay kludge's.
    let mut out = Collection {
        name: old.name.clone(),
        vars: old.vars.clone(),
        linked_path: old.linked_path.clone(),
        source_url: old.source_url.clone(),
        source_base: old.source_base.clone(),
        requests: m.requests,
        folders: fresh.folders,
        auth: fresh.auth,
        headers: fresh.headers,
        folder_settings: fresh.folder_settings,
        pre_script: fresh.pre_script,
        post_script: fresh.post_script,
        tests: fresh.tests,
    };
    for f in m.kept_folders {
        if !f.is_empty() && !out.folders.contains(&f) {
            out.folders.push(f);
        }
    }
    out.normalize();
    (out, m.counts)
}

/// [`merge_sourced`]'s answer.
struct Sourced {
    requests: Vec<SavedRequest>,
    counts: RefreshCounts,
    /// Requests kept that no source made (made in kludge).
    kept: usize,
    /// Those requests' folders.
    kept_folders: Vec<String>,
}

/// Fold `fresh` requests (each keyed by `source_path`, hashed in
/// `source_hash`) into `old`: in `old`'s order, a request whose hash moved
/// is updated ([`updated_from_file`]: its timeout / redirect settings and
/// OAuth tokens stay), one whose key is gone is removed, one the source
/// made unchanged is kept as it is (edits included), and new keys are
/// appended; requests with no key (made in kludge) are kept.
fn merge_sourced(old: &[SavedRequest], fresh: Vec<SavedRequest>) -> Sourced {
    let mut counts = RefreshCounts::default();
    // In source order; taken out as they are matched.
    let mut fresh_reqs: Vec<Option<SavedRequest>> = fresh
        .into_iter()
        .filter(|r| !r.source_path.is_empty())
        .map(Some)
        .collect();
    let by_path: std::collections::HashMap<String, usize> = fresh_reqs
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.as_ref().map(|r| (r.source_path.clone(), i)))
        .collect();
    let mut requests = Vec::with_capacity(old.len());
    let mut kept_folders: Vec<String> = Vec::new();
    let mut kept = 0;
    for r in old {
        if r.source_path.is_empty() {
            kept += 1;
            kept_folders.push(r.folder.clone());
            requests.push(r.clone());
            continue;
        }
        let fresh = by_path
            .get(&r.source_path)
            .and_then(|&i| fresh_reqs[i].take());
        match fresh {
            None => counts.removed += 1,
            Some(f) if f.source_hash == r.source_hash => requests.push(r.clone()),
            Some(f) => {
                counts.updated += 1;
                requests.push(updated_from_file(r, f));
            }
        }
    }
    for f in fresh_reqs.into_iter().flatten() {
        counts.added += 1;
        requests.push(f);
    }
    Sourced {
        requests,
        counts,
        kept,
        kept_folders,
    }
}

/// The collection var a definition imported from a link names its server
/// by (`{{BASE}}/users`); a profile's `BASE` still wins (the vars order).
pub const SPEC_BASE_VAR: &str = "BASE";

/// What `kludge http import <url>` did (its `--json`, field for field).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpecReport {
    /// The collection's name in kludge.
    pub collection: String,
    /// The URL given (a docs page, the definition itself, an origin).
    pub source: String,
    /// The definition URL fetched (`Collection::source_url`).
    pub definition: String,
    /// A new collection (else an update of the one from `definition`).
    pub created: bool,
    /// Requests in the collection now.
    pub requests: usize,
    /// Operations new to the collection.
    pub added: usize,
    /// Operations whose spec changed (updated from it).
    pub updated: usize,
    /// Operations the spec no longer has (removed).
    pub removed: usize,
    /// Requests no operation made (made in kludge), kept as they are.
    pub kept: usize,
    /// Every request's path, exactly as `kludge http ls --json` prints
    /// it, in tree order.
    pub paths: Vec<String>,
}

impl SpecReport {
    /// The text line: `imported <collection> from <definition>: N requests
    /// (+a ~u -r, k kept)`.
    pub fn summary(&self) -> String {
        format!(
            "imported {} from {}: {} requests (+{} ~{} -{}, {} kept)",
            self.collection,
            self.definition,
            self.requests,
            self.added,
            self.updated,
            self.removed,
            self.kept
        )
    }
}

/// Store an OpenAPI 3 definition fetched from a link (`text` from
/// `definition`, found from the `source` URL given): a collection named
/// after `info.title` (made unique) whose var [`SPEC_BASE_VAR`] is the
/// server URL (`openapi::server_url`) and whose requests remember their
/// operation; or, when a collection already came from `definition`
/// (`Collection::source_url`), that collection updated ([`merge_spec`]).
/// Shared by `kludge http import <url>` (directly, or in the server for
/// `ClientMsg::HttpUrlImport`). The fetch is the CLI's: nothing here
/// touches the network.
pub fn import_spec(
    kv: &std::sync::Arc<dyn KvStore>,
    text: &str,
    definition: &str,
    source: &str,
) -> Result<SpecReport, String> {
    match openapi::kind_of(text) {
        openapi::DocKind::OpenApi3 => {}
        openapi::DocKind::Swagger2 => {
            return Err(format!(
                "{definition} is Swagger 2.0 (only OpenAPI 3 is imported)"
            ));
        }
        openapi::DocKind::Other => {
            return Err(format!("{definition} is not an OpenAPI 3 definition"));
        }
    }
    let base = openapi::server_url(text, definition);
    let opts = openapi::ParseOpts {
        base_var: SPEC_BASE_VAR.into(),
        base_url: Some(base.clone()),
        op_keys: true,
    };
    let fresh = openapi::parse_with(text, &opts)?.collection;
    let existing = crate::load_collections(&**kv);
    let (c, counts, kept, created) = match existing.iter().find(|c| c.source_url == definition) {
        Some(old) => {
            let (merged, counts, kept) = merge_spec(old, fresh, &base);
            (merged, counts, kept, false)
        }
        None => {
            let mut c = fresh;
            c.source_url = definition.to_string();
            c.source_base = base;
            let taken: Vec<String> = existing.iter().map(|c| c.name.clone()).collect();
            c.name = unique_name(&c.name, &taken);
            c.normalize();
            let counts = RefreshCounts {
                added: c.requests.len(),
                ..RefreshCounts::default()
            };
            (c, counts, 0, true)
        }
    };
    save_row(&**kv, &c)?;
    let paths = crate::runner::requests_in_order(&c, "")
        .into_iter()
        .map(|i| {
            format!(
                "{}/{}",
                c.name,
                crate::headless::request_rel(&c.requests[i])
            )
        })
        .collect();
    Ok(SpecReport {
        collection: c.name.clone(),
        source: source.to_string(),
        definition: definition.to_string(),
        created,
        requests: c.requests.len(),
        added: counts.added,
        updated: counts.updated,
        removed: counts.removed,
        kept,
        paths,
    })
}

/// Fold a fresh parse of the definition `old` came from into it: each
/// operation (keyed by method and path template) updated / added /
/// removed ([`merge_sourced`]); requests no operation made kept; the
/// collection's name, vars, auth, headers, folder settings and scripts
/// kept - except [`SPEC_BASE_VAR`], set to `base` while it still holds
/// the server URL of the last import (`source_base`). Returns the
/// collection, the counts and how many requests were kept as made in
/// kludge.
pub fn merge_spec(
    old: &Collection,
    fresh: Collection,
    base: &str,
) -> (Collection, RefreshCounts, usize) {
    let m = merge_sourced(&old.requests, fresh.requests);
    let mut out = old.clone();
    out.requests = m.requests;
    for v in out.vars.iter_mut().filter(|v| v.key == SPEC_BASE_VAR) {
        if v.value == old.source_base {
            v.value = base.to_string();
        }
    }
    out.source_base = base.to_string();
    // The spec's folders first, then those still holding a request or
    // carrying settings of their own.
    let mut folders = fresh.folders;
    for f in &old.folders {
        let used =
            out.requests.iter().any(|r| &r.folder == f) || old.folder_settings.contains_key(f);
        if used && !folders.contains(f) {
            folders.push(f.clone());
        }
    }
    out.folders = folders;
    out.normalize();
    (out, m.counts, m.kept)
}

fn updated_from_file(old: &SavedRequest, mut f: SavedRequest) -> SavedRequest {
    f.timeout_ms = old.timeout_ms;
    f.follow_redirects = old.follow_redirects;
    f.max_redirects = old.max_redirects;
    let (o, n) = (&old.auth.oauth, &mut f.auth.oauth);
    n.access_token = o.access_token.clone();
    n.refresh_token = o.refresh_token.clone();
    n.expires_at = o.expires_at;
    n.token_key = o.token_key.clone();
    f
}

/// Split `url` at its query: `(base, pairs)`, the pairs undecoded.
pub(crate) fn split_query(url: &str) -> (String, Vec<(String, String)>) {
    let Some((base, q)) = url.split_once('?') else {
        return (url.to_string(), Vec::new());
    };
    let q = q.split('#').next().unwrap_or("");
    let pairs = q
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (kv.to_string(), String::new()),
        })
        .collect();
    (base.to_string(), pairs)
}

pub(crate) fn kv(key: &str, value: &str, enabled: bool) -> KvPair {
    KvPair {
        key: key.to_string(),
        value: value.to_string(),
        enabled,
        secret: false,
    }
}

/// A fresh request with the tab's defaults.
pub(crate) fn blank_request(name: &str, method: &str) -> SavedRequest {
    SavedRequest {
        name: name.to_string(),
        method: method.to_ascii_uppercase(),
        timeout_ms: crate::default_timeout_ms(),
        follow_redirects: true,
        max_redirects: crate::default_max_redirects(),
        ..SavedRequest::default()
    }
}

/// `text` pretty-printed with a 2-space indent when it is JSON, else as is.
pub(crate) fn pretty(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| text.to_string())
}

/// A folder path joined from segments (`a/b`), each trimmed of `/`.
pub(crate) fn join_folder(parent: &str, name: &str) -> String {
    let name = name.trim().replace('/', "-");
    if parent.is_empty() {
        name
    } else {
        format!("{parent}/{name}")
    }
}

/// Names already used in one folder of `c` (case-insensitive checks).
pub(crate) fn names_in(c: &Collection, folder: &str) -> HashSet<String> {
    c.requests
        .iter()
        .filter(|r| r.folder == folder)
        .map(|r| r.name.to_lowercase())
        .collect()
}

/// A path relative to `root`, `/`-separated.
pub(crate) fn rel_path(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The first 16 bytes of the SHA-256 of `bytes`, hex.
pub(crate) fn content_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(bytes);
    d.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// For tests and probes: a unique scratch directory.
#[cfg(test)]
pub(crate) fn scratch_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::AtomicUsize;
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "kludge-http-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests;
