//! `kludge http import --curl`: one curl command into a named collection
//! and folder ([`import_curl`]), and the parse-only preview the CLI's
//! `--dry-run` prints ([`preview_curl`]).
//!
//! **Matched first** (8.1, [`import_curl_matched`]): when the collection
//! exists and has requests, a command that is one of them
//! (`curl_match.rs`) becomes an **entry** of the collection - vars = what
//! the match captured, the body when it differs from the request's,
//! the headers minus `Authorization` / `Cookie` / `Host` /
//! `Content-Length` and minus those equal to the request's own (or its
//! folders' / collection's) - and no request is added. Several matching
//! with as many literal segments is a refusal; no match (or `--name`) is
//! a new request as before.
//!
//! Placement ([`place_request`], shared with a path import of a file
//! holding a curl command): the collection is `--collection` (default
//! [`CURL_COLLECTION`]; an existing one matched exactly, then in any
//! case) and made when missing; the folder is `--folder a/b` (each level
//! matched in any case, made when missing); the name is `--name`, else
//! `METHOD /path`. A name already used in that folder (any case) is
//! refused when it was given with `--name`, made unique (`name (2)`) when
//! it is the default; `replace` overwrites that request where it stands.
//!
//! The preview masks by the store's one rule (`kludge_storage::mask_value`:
//! a `{key, value}` pair by `is_masked_var`, the credential headers, a
//! secret-looking JSON field), so a dry run never prints a credential.

use std::collections::BTreeMap;
use std::sync::Arc;

use kludge_storage::{KvStore, MASK, Shown, mask_value};
use serde::Serialize;

use super::{CURL_COLLECTION, save_row, unique_name};
use crate::{AuthKind, BodyKind, Collection, SavedRequest};

/// At most this many characters of a body in a preview (`...` included).
pub const PREVIEW_CHARS: usize = 200;

/// Where a curl import goes and what it is called (the CLI's flags).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CurlImportOpts {
    /// `None` = [`CURL_COLLECTION`].
    pub collection: Option<String>,
    /// `a/b`; `None` = the collection's root.
    pub folder: Option<String>,
    /// `None` = `METHOD /path`.
    pub name: Option<String>,
    /// Overwrite a request of that name in that folder (or an entry of
    /// that name).
    pub replace: bool,
    /// `--entry <name>`: the entry's name when the command matches a
    /// request (8.1).
    pub entry: Option<String>,
    /// The profile whose vars resolve the requests' URLs for the match;
    /// `None` = `local`.
    pub profile: Option<String>,
}

impl CurlImportOpts {
    /// The options tidied (trimmed; a folder without leading / trailing
    /// `/`, an empty one dropped), or why they are unusable: an empty
    /// collection or name, a collection name with `/`, an empty folder
    /// level (`a//b`). The message names the flag.
    pub fn checked(&self) -> Result<CurlImportOpts, String> {
        let collection = match self.collection.as_deref().map(str::trim) {
            None => None,
            Some("") => return Err("--collection: a name, not empty".into()),
            Some(c) if c.contains('/') => {
                return Err(format!("--collection `{c}`: a collection name has no /"));
            }
            Some(c) => Some(c.to_string()),
        };
        let folder = match self.folder.as_deref().map(|f| f.trim().trim_matches('/')) {
            None | Some("") => None,
            Some(f) => {
                let levels: Vec<&str> = f.split('/').map(str::trim).collect();
                if levels.iter().any(|l| l.is_empty()) {
                    return Err(format!("--folder `{f}`: an empty folder name"));
                }
                Some(levels.join("/"))
            }
        };
        let name = match self.name.as_deref().map(str::trim) {
            None => None,
            Some("") => return Err("--name: a name, not empty".into()),
            Some(n) => Some(n.to_string()),
        };
        let entry = match self.entry.as_deref() {
            None => None,
            Some(e) => Some(
                crate::entries::check_name(e).map_err(|why| format!("--entry: {why}"))?,
            ),
        };
        if entry.is_some() && name.is_some() {
            return Err("--entry names an entry, --name a new request: give one".into());
        }
        Ok(CurlImportOpts {
            collection,
            folder,
            name,
            replace: self.replace,
            entry,
            profile: self
                .profile
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string),
        })
    }
}

/// Why a curl import did nothing, the message without a prefix: a usage
/// error (exit 2), a refusal of the 8.1 match (exit 1: a tie, a taken
/// entry name, `--entry` with no match), or a request import's refusal
/// as before 8.1 (exit 1: a taken `--name`, no URL).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CurlError {
    Usage(String),
    Failed(String),
    Request(String),
}

impl CurlError {
    /// The message, whichever it is.
    pub fn message(&self) -> &str {
        match self {
            Self::Usage(m) | Self::Failed(m) | Self::Request(m) => m,
        }
    }
}

/// An entry a curl command made (or, dry run, would make).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct EntryImported {
    /// The collection's name as stored.
    pub collection: String,
    /// The request it matched (`collection/folder/name`).
    pub matched: String,
    /// `None`: a dry run with no `--entry` and nothing captured.
    pub entry: Option<String>,
    /// What the match captured, in URL order.
    pub vars: Vec<(String, String)>,
    /// The entry's header names.
    pub headers: Vec<String>,
    /// The command's header names left out.
    pub dropped: Vec<String>,
    /// The entry carries a body.
    pub body: bool,
    /// A new entry was saved.
    pub created: bool,
    /// An entry of that name was overwritten (`replace`).
    pub updated: bool,
}

impl std::fmt::Debug for EntryImported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntryImported")
            .field("collection", &self.collection)
            .field("matched", &self.matched)
            .field("entry", &self.entry)
            .field("vars", &self.vars.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field("headers", &self.headers)
            .field("dropped", &self.dropped)
            .field("body", &self.body)
            .field("created", &self.created)
            .field("updated", &self.updated)
            .finish()
    }
}

impl EntryImported {
    /// `(matches flows/executeFlow; FLOW_ID=1234; 1 header, body)`, a
    /// secret var's value masked (`is_secret_key`).
    pub fn detail(&self) -> String {
        let vars: Vec<String> = self
            .vars
            .iter()
            .map(|(k, v)| {
                let v = if kludge_storage::is_secret_key(k) && !v.is_empty() {
                    MASK
                } else {
                    v.as_str()
                };
                format!("{k}={v}")
            })
            .collect();
        format!(
            "(matches {}; {}; {})",
            self.matched,
            if vars.is_empty() {
                "no vars".to_string()
            } else {
                vars.join(" ")
            },
            crate::entries::what_it_holds(self.headers.len(), self.body)
        )
    }
}

/// What [`import_curl_matched`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CurlDone {
    /// No match (or `--name`): a new request, saved.
    Request(CurlImported),
    /// A dry run with no match: a new request into this collection would
    /// be made (the CLI prints [`preview_curl`]'s); `created_collection`:
    /// the collection is not there yet.
    WouldAddRequest {
        collection: String,
        created_collection: bool,
        /// 8.5: the request it came closest to, and why it is not one.
        near: Option<super::Near>,
    },
    /// A match: an entry.
    Entry(EntryImported),
}

/// `kludge http import --curl` (8.1): matched first (see the module doc),
/// else a new request as [`import_curl`] makes it. `dry_run` saves
/// nothing: a match answers what it would save (its name `--entry`, else
/// the first captured value, else `None`; a taken name is not checked).
pub fn import_curl_matched(
    kv: &Arc<dyn KvStore>,
    text: &str,
    opts: &CurlImportOpts,
    dry_run: bool,
) -> Result<CurlDone, CurlError> {
    let opts = opts.checked().map_err(CurlError::Usage)?;
    let (curl, left_out) = curl_request_kept(text).map_err(CurlError::Request)?;
    // 8.9: a flow endpoint's curl is always a flow (unless `--name` asks
    // for a request).
    if opts.name.is_none()
        && let Some((word, id)) = super::curl_match::flow_literal(&curl.url)
    {
        return flow_of_curl(kv, &curl, left_out, &opts, dry_run, word, &id).map(CurlDone::Entry);
    }
    let want = opts.collection.as_deref().unwrap_or(CURL_COLLECTION);
    let found = if opts.name.is_some() {
        None
    } else {
        let all = crate::load_collections(&**kv);
        all.iter()
            .position(|c| c.name == want)
            .or_else(|| all.iter().position(|c| c.name.eq_ignore_ascii_case(want)))
            .map(|i| all[i].clone())
    };
    let mut near = None;
    if let Some(c) = found.filter(|c| !c.requests.is_empty()) {
        let profile = crate::entries::profile_vars(
            kv,
            opts.profile
                .as_deref()
                .unwrap_or(kludge_storage::DEFAULT_PROFILES[0]),
        );
        let all = super::curl_match::matches(&c, &profile, &curl);
        let best = super::curl_match::best(&all).map_err(|(a, b)| {
            CurlError::Failed(format!(
                "the curl matches {a} and {b} - pass --name to import it as a request"
            ))
        })?;
        if let Some(m) = best {
            return entry_of_match(kv, &c, m, &curl, left_out, &opts, dry_run)
                .map(CurlDone::Entry);
        }
        near = super::curl_match::nearest(&c, &profile, &curl);
        if opts.entry.is_some() {
            return Err(CurlError::Failed(format!(
                "the curl matches no request of {}{}",
                c.name,
                near.as_ref()
                    .map(|n| format!(" (nearest {}: {})", n.path, n.why))
                    .unwrap_or_default()
            )));
        }
    } else if opts.entry.is_some() {
        return Err(CurlError::Failed(format!(
            "the curl matches no request of {want}"
        )));
    }
    if dry_run {
        let all = crate::load_collections(&**kv);
        let found = all
            .iter()
            .find(|c| c.name == want)
            .or_else(|| all.iter().find(|c| c.name.eq_ignore_ascii_case(want)));
        return Ok(CurlDone::WouldAddRequest {
            collection: found.map_or_else(|| want.to_string(), |c| c.name.clone()),
            created_collection: found.is_none(),
            near,
        });
    }
    place_request(kv, curl, &opts)
        .map(|mut done| {
            done.dropped = left_out;
            done.near = near;
            CurlDone::Request(done)
        })
        .map_err(CurlError::Request)
}

/// What a flow of request `req` of `c` holds for `theirs` (a curl's
/// request, or a request saved with its id typed in): see
/// [`what_a_flow_holds`].
pub(crate) struct FlowHeld {
    pub body: Option<String>,
    pub body_kind: Option<String>,
    pub headers: BTreeMap<String, String>,
    /// The header names left out (`left_out` first).
    pub dropped: Vec<String>,
}

/// The body and headers an entry of request `req` of `c` keeps from
/// `theirs`, `vars` its vars: the body when it has one and it is not the
/// request's (its vars substituted; a `text` body that parses as JSON is
/// `json`); the enabled headers minus [`NEVER_HELD`], minus any equal to
/// the request's effective one and minus a JSON body's own `Content-Type`
/// - each named in `dropped`.
///
/// [`NEVER_HELD`]: crate::entries::NEVER_HELD
pub(crate) fn what_a_flow_holds(
    c: &Collection,
    req: usize,
    theirs: &SavedRequest,
    vars: &BTreeMap<String, String>,
    left_out: Vec<String>,
) -> FlowHeld {
    use crate::entries;
    let r = &c.requests[req];
    let text = entries::body_text(theirs);
    let ours = crate::apply_vars(&entries::body_text(r), vars);
    let (body, body_kind) = if text.trim().is_empty() || entries::same_body(&text, &ours) {
        (None, None)
    } else {
        let mut kind = entries::kind_name(theirs).unwrap_or("text");
        if kind == "text"
            && serde_json::from_str::<serde_json::Value>(text.trim())
                .is_ok_and(|v| v.is_object() || v.is_array())
        {
            kind = "json";
        }
        (Some(text), Some(kind.to_string()))
    };
    // Headers: never the credentials, never what the request sends anyway.
    let (inherited, _) = crate::inherit::effective(Some(c), &r.folder, &r.headers, &r.auth);
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    let mut dropped = left_out;
    let json_body = matches!(body_kind.as_deref(), Some("json"))
        || (body_kind.is_none() && r.body_kind == crate::BodyKind::Json);
    for h in theirs
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
    {
        let name = h.key.trim();
        let never = entries::NEVER_HELD
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n));
        let same = inherited.iter().any(|x| {
            x.enabled
                && x.key.trim().eq_ignore_ascii_case(name)
                && crate::apply_vars(&x.value, vars) == h.value
        });
        // The JSON body's own `Content-Type` is the request's already.
        let implied = json_body
            && name.eq_ignore_ascii_case("content-type")
            && h.value
                .split(';')
                .next()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
        if never || same || implied {
            if !dropped.iter().any(|d| d.eq_ignore_ascii_case(name)) {
                dropped.push(name.to_string());
            }
            continue;
        }
        headers.retain(|k, _| !k.eq_ignore_ascii_case(name));
        headers.insert(name.to_string(), h.value.clone());
    }
    FlowHeld {
        body,
        body_kind,
        headers,
        dropped,
    }
}

/// The collections holding a flow template for `word` (a request whose
/// URL ends `<word>/{{VAR}}`), in store order.
pub(crate) fn flow_holders(all: &[Collection], word: &str) -> Vec<usize> {
    all.iter()
        .enumerate()
        .filter(|(_, c)| {
            c.requests.iter().any(|r| {
                super::curl_match::flow_template_var(&r.url).is_some_and(|(w, _)| w == word)
            })
        })
        .map(|(i, _)| i)
        .collect()
}

/// 8.9: a curl of a flow endpoint (`<word>/<id>`, [`FLOW_TARGETS`]) as a
/// flow. The collection: the asked one when it holds a `<word>/{{VAR}}`
/// request, else the one collection that does (none or several: a
/// refusal naming them, nothing saved). Its requests are matched as any
/// curl's; with no match (another host typed out, another method) the
/// flow still goes on that request, `VAR` = the id.
///
/// [`FLOW_TARGETS`]: super::curl_match::FLOW_TARGETS
fn flow_of_curl(
    kv: &Arc<dyn KvStore>,
    curl: &SavedRequest,
    left_out: Vec<String>,
    opts: &CurlImportOpts,
    dry_run: bool,
    word: &str,
    id: &str,
) -> Result<EntryImported, CurlError> {
    let all = crate::load_collections(&**kv);
    let holders = flow_holders(&all, word);
    let asked = opts.collection.as_deref().and_then(|want| {
        holders
            .iter()
            .copied()
            .find(|&i| all[i].name == want)
            .or_else(|| {
                holders
                    .iter()
                    .copied()
                    .find(|&i| all[i].name.eq_ignore_ascii_case(want))
            })
    });
    let ci = match (asked, holders.as_slice()) {
        (Some(i), _) => i,
        (None, [one]) => *one,
        (None, []) => {
            return Err(CurlError::Failed(format!(
                "the curl is a flow ({word}/{id}) but no collection has a {word}/{{{{FLOWID}}}} request - import that collection first (--name imports the curl as a request)"
            )));
        }
        (None, many) => {
            let names: Vec<&str> = many.iter().map(|&i| all[i].name.as_str()).collect();
            return Err(CurlError::Failed(format!(
                "the curl is a flow ({word}/{id}) and {} collections have a {word} request: {} - pick one with --collection",
                names.len(),
                names.join(", ")
            )));
        }
    };
    let c = &all[ci];
    let profile = crate::entries::profile_vars(
        kv,
        opts.profile
            .as_deref()
            .unwrap_or(kludge_storage::DEFAULT_PROFILES[0]),
    );
    let found = super::curl_match::matches(c, &profile, curl);
    let is_template = |i: usize| {
        super::curl_match::flow_template_var(&c.requests[i].url).is_some_and(|(w, _)| w == word)
    };
    let found: Vec<_> = found.into_iter().filter(|m| is_template(m.req)).collect();
    let best = super::curl_match::best(&found).map_err(|(a, b)| {
        CurlError::Failed(format!(
            "the curl matches {a} and {b} - pass --name to import it as a request"
        ))
    })?;
    let m = match best {
        Some(m) => m.clone(),
        None => {
            // The template, its method first, the id as its var.
            let templates: Vec<(usize, String)> = crate::runner::requests_in_order(c, "")
                .into_iter()
                .filter_map(|i| {
                    super::curl_match::flow_template_var(&c.requests[i].url)
                        .filter(|(w, _)| *w == word)
                        .map(|(_, var)| (i, var))
                })
                .collect();
            let pick = templates
                .iter()
                .find(|(i, _)| c.requests[*i].method.eq_ignore_ascii_case(&curl.method))
                .or(templates.first())
                .cloned();
            let Some((req, var)) = pick else {
                return Err(CurlError::Failed(format!(
                    "{} has no {word}/{{{{FLOWID}}}} request",
                    c.name
                )));
            };
            super::curl_match::Match {
                req,
                path: format!(
                    "{}/{}",
                    c.name,
                    crate::headless::request_rel(&c.requests[req])
                ),
                captures: vec![(var, id.to_string())],
                literals: 0,
                home: false,
            }
        }
    };
    entry_of_match(kv, c, &m, curl, left_out, opts, dry_run)
}

/// The entry `curl` makes of match `m` of `c` (saved unless `dry_run`).
fn entry_of_match(
    kv: &Arc<dyn KvStore>,
    c: &Collection,
    m: &super::curl_match::Match,
    curl: &SavedRequest,
    left_out: Vec<String>,
    opts: &CurlImportOpts,
    dry_run: bool,
) -> Result<EntryImported, CurlError> {
    use crate::entries::{self, Entry};
    let vars: BTreeMap<String, String> = m.captures.iter().cloned().collect();
    let held = what_a_flow_holds(c, m.req, curl, &vars, left_out);
    let (body, body_kind, headers, dropped) =
        (held.body, held.body_kind, held.headers, held.dropped);
    let name = match (&opts.entry, m.captures.first()) {
        (Some(n), _) => Some(n.clone()),
        (None, Some((_, v))) if dry_run => Some(v.clone()),
        (None, Some((_, v))) => Some(
            entries::check_name(v).map_err(|why| {
                CurlError::Usage(format!(
                    "the curl matches {} but its first captured value is no entry name ({why}) - name it with --entry",
                    m.path
                ))
            })?,
        ),
        (None, None) if dry_run => None,
        (None, None) => {
            return Err(CurlError::Usage(format!(
                "the curl matches {} but captures nothing - name it with --entry",
                m.path
            )));
        }
    };
    let mut done = EntryImported {
        collection: c.name.clone(),
        matched: m.path.clone(),
        entry: name.clone(),
        vars: m.captures.clone(),
        headers: headers.keys().cloned().collect(),
        dropped,
        body: body.is_some(),
        created: false,
        updated: false,
    };
    if dry_run {
        return Ok(done);
    }
    let name = name.unwrap_or_default();
    let mut e = Entry::new(&c.name, &name);
    e.request = Some(m.path.clone());
    e.vars = vars;
    e.body = body;
    e.body_kind = body_kind;
    e.headers = headers;
    if !opts.replace && let Some(old) = entries::find(&**kv, &c.name, &name) {
        return Err(CurlError::Failed(format!(
            "entry `{}` exists in {} (--replace overwrites)",
            old.name, c.name
        )));
    }
    let replaced = entries::save(&**kv, e, opts.replace).map_err(CurlError::Failed)?;
    done.created = !replaced;
    done.updated = replaced;
    Ok(done)
}

/// What a curl import saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CurlImported {
    /// The collection's name as stored.
    pub collection: String,
    /// `a/b`, `None` at the collection's root.
    pub folder: Option<String>,
    /// The request's name.
    pub name: String,
    /// `collection/folder/name`, exactly as `kludge http ls` prints it.
    pub path: String,
    /// The collection did not exist before.
    pub created_collection: bool,
    /// An existing request was overwritten (`replace`).
    pub replaced: bool,
    /// The credential headers the command had and the import left out
    /// ([`without_credentials`]).
    pub dropped: Vec<String>,
    /// 8.5: the collection's request the command came closest to, and why
    /// it is not one (no match only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near: Option<super::Near>,
}

/// Whether `text` is a curl command (the format detection's rule: `curl`
/// then a space, a tab or a line continuation; a leading `$ ` allowed).
pub fn is_curl_command(text: &str) -> bool {
    matches!(super::detect_text(text), Some(super::Format::Curl))
}

/// The request `text` (a curl command) makes, named `METHOD /path`,
/// with no credential ([`without_credentials`]).
pub fn curl_request(text: &str) -> Result<SavedRequest, String> {
    curl_request_kept(text).map(|(r, _)| r)
}

/// [`curl_request`] and the names of what it left out, in the order
/// the command had them (`Authorization`, `Proxy-Authorization`).
pub fn curl_request_kept(text: &str) -> Result<(SavedRequest, Vec<String>), String> {
    let mut r = crate::parse_curl(text.trim())
        .map(crate::curl::request_from)
        .ok_or_else(|| "not a curl command kludge reads (it needs a URL)".to_string())?;
    let dropped = without_credentials(&mut r);
    Ok((r, dropped))
}

/// The headers an import never keeps (any case): the token presets and
/// the profiles supply credentials, so a copied one (Bruno writes the
/// request's `Authorization` into its curl) would be stale or someone
/// else's.
pub const CREDENTIAL_HEADERS: &[&str] = &["Authorization", "Proxy-Authorization"];

/// Take every credential out of an imported request: the
/// [`CREDENTIAL_HEADERS`] rows (`-H`, `--oauth2-bearer`, `-U`) and a
/// `-u` Basic auth (named `Authorization`). Returns the names left out,
/// each once, spelled as [`CREDENTIAL_HEADERS`] spells them.
pub fn without_credentials(r: &mut SavedRequest) -> Vec<String> {
    let mut dropped: Vec<String> = Vec::new();
    let mut note = |name: &str| {
        if !dropped.iter().any(|d| d == name) {
            dropped.push(name.to_string());
        }
    };
    if r.auth.kind == AuthKind::Basic {
        note("Authorization");
        r.auth = crate::Auth::default();
    }
    // `https://user:pass@host/...` is curl's `-u` too.
    if let Some(at) = r.url.find("://").map(|i| i + 3) {
        let end = r.url[at..]
            .find(['/', '?', '#'])
            .map_or(r.url.len(), |e| at + e);
        if let Some(cut) = r.url[at..end].rfind('@') {
            r.url.replace_range(at..=at + cut, "");
            note("Authorization");
        }
    }
    r.headers.retain(|h| {
        match CREDENTIAL_HEADERS
            .iter()
            .find(|c| h.key.trim().eq_ignore_ascii_case(c))
        {
            Some(c) => {
                note(c);
                false
            }
            None => true,
        }
    });
    dropped
}

/// Parse `text` and save its request where `opts` say (see the module
/// doc). Writes one collection row, nothing else; every session's HTTP
/// tab re-reads on its next poll.
pub fn import_curl(
    kv: &Arc<dyn KvStore>,
    text: &str,
    opts: &CurlImportOpts,
) -> Result<CurlImported, String> {
    let opts = opts.checked()?;
    let (r, dropped) = curl_request_kept(text)?;
    let mut done = place_request(kv, r, &opts)?;
    done.dropped = dropped;
    Ok(done)
}

/// `folder` as `c` already spells it, level by level (any case), the rest
/// as given.
fn resolve_folder(c: &Collection, folder: &str) -> String {
    let mut acc = String::new();
    for level in folder.split('/') {
        let want = if acc.is_empty() {
            level.to_string()
        } else {
            format!("{acc}/{level}")
        };
        acc = c
            .folders
            .iter()
            .find(|f| f.eq_ignore_ascii_case(&want))
            .cloned()
            .unwrap_or(want);
    }
    acc
}

/// Save `r` into the collection / folder `opts` name (`opts` already
/// [`CurlImportOpts::checked`]); see the module doc for the name rules.
pub(crate) fn place_request(
    kv: &Arc<dyn KvStore>,
    mut r: SavedRequest,
    opts: &CurlImportOpts,
) -> Result<CurlImported, String> {
    let existing = crate::load_collections(&**kv);
    let want = opts.collection.as_deref().unwrap_or(CURL_COLLECTION);
    let found = existing.iter().position(|c| c.name == want).or_else(|| {
        existing
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(want))
    });
    let created_collection = found.is_none();
    let mut c = match found {
        Some(i) => existing.into_iter().nth(i).unwrap_or_default(),
        None => Collection {
            name: want.to_string(),
            ..Collection::default()
        },
    };
    let folder = opts
        .folder
        .as_deref()
        .map(|f| resolve_folder(&c, f))
        .unwrap_or_default();
    r.folder = folder.clone();
    r.source_path.clear();
    r.source_hash.clear();
    if let Some(n) = &opts.name {
        r.name = n.clone();
    }
    let place = if folder.is_empty() {
        c.name.clone()
    } else {
        format!("{}/{folder}", c.name)
    };
    let clash = c
        .requests
        .iter()
        .position(|x| x.folder == folder && x.name.eq_ignore_ascii_case(&r.name));
    let mut replaced = false;
    match clash {
        Some(i) if opts.replace => {
            c.requests[i] = r.clone();
            replaced = true;
        }
        Some(_) if opts.name.is_some() => {
            return Err(format!(
                "request `{}` already exists in {place} (--replace overwrites it)",
                r.name
            ));
        }
        Some(_) => {
            let taken: Vec<String> = c
                .requests
                .iter()
                .filter(|x| x.folder == folder)
                .map(|x| x.name.clone())
                .collect();
            r.name = unique_name(&r.name, &taken);
            c.requests.push(r.clone());
        }
        None => c.requests.push(r.clone()),
    }
    if !folder.is_empty() && !c.folders.contains(&folder) {
        c.folders.push(folder.clone());
    }
    c.normalize();
    save_row(&**kv, &c)?;
    Ok(CurlImported {
        path: format!("{place}/{}", r.name),
        collection: c.name,
        folder: (!folder.is_empty()).then_some(folder),
        name: r.name,
        created_collection,
        replaced,
        dropped: Vec::new(),
        near: None,
    })
}

/// One header or query pair of a preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewVar {
    pub key: String,
    /// `********` when `masked`.
    pub value: String,
    pub masked: bool,
}

/// A preview's body: `kind` is `json` / `form` / `text` / `none`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewBody {
    pub kind: &'static str,
    /// At most [`PREVIEW_CHARS`] characters, secrets masked.
    pub preview: String,
}

/// What a curl command would import, nothing written (`--dry-run`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CurlPreview {
    pub method: String,
    /// Without the query (that is `query`); a password in it masked.
    pub url: String,
    /// The name it would get: the one given, else `METHOD /path`.
    pub name: String,
    pub headers: Vec<PreviewVar>,
    pub query: Vec<PreviewVar>,
    pub body: PreviewBody,
    /// `bearer` / `basic`, else `None` - of what is kept, so `None`
    /// since 8.3.1: every credential is left out.
    pub auth: Option<&'static str>,
    /// The credentials left out ([`without_credentials`]).
    pub dropped: Vec<String>,
}

impl CurlPreview {
    /// Whether anything was masked.
    pub fn masked(&self) -> bool {
        self.headers.iter().chain(&self.query).any(|v| v.masked)
            || self.body.preview.contains(MASK)
            || self.url.contains(MASK)
    }
}

/// Parse `text` and describe the request it makes, secrets masked; `name`
/// is the name it would be given (`None` = `METHOD /path`).
pub fn preview_curl(text: &str, name: Option<&str>) -> Result<CurlPreview, String> {
    let (r, dropped) = curl_request_kept(text)?;
    let vars = |rows: &[crate::KvPair]| -> Vec<PreviewVar> {
        rows.iter()
            .map(|p| masked_var(&p.key, &p.value, p.secret))
            .collect()
    };
    let auth = if r.auth.kind == AuthKind::Basic {
        Some("basic")
    } else {
        r.headers
            .iter()
            .filter(|h| h.key.eq_ignore_ascii_case("authorization"))
            .find_map(|h| {
                let v = h.value.trim_start().to_ascii_lowercase();
                if v.starts_with("bearer ") {
                    Some("bearer")
                } else if v.starts_with("basic ") {
                    Some("basic")
                } else {
                    None
                }
            })
    };
    Ok(CurlPreview {
        method: r.method.clone(),
        url: mask_userinfo(&r.url),
        name: name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map_or_else(|| r.name.clone(), str::to_string),
        headers: vars(&r.headers),
        query: vars(&r.params),
        body: body_preview(&r),
        auth,
        dropped,
    })
}

/// `key = value` by the store's masking rule (`mask_value` over a
/// var-shaped object: flagged, `is_secret_key`, or a credential header).
fn masked_var(key: &str, value: &str, secret: bool) -> PreviewVar {
    let obj = serde_json::json!({ "key": key, "value": value, "secret": secret });
    let masked = mask_value("", obj.to_string().as_bytes()).masked;
    PreviewVar {
        key: key.to_string(),
        value: if masked {
            MASK.to_string()
        } else {
            value.to_string()
        },
        masked,
    }
}

/// `scheme://user:password@host...` with the password masked.
fn mask_userinfo(url: &str) -> String {
    let Some(i) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[i + 3..];
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some(at) = rest[..auth_end].rfind('@') else {
        return url.to_string();
    };
    match rest[..at].split_once(':') {
        Some((user, pass)) if !pass.is_empty() => {
            format!("{}{user}:{MASK}{}", &url[..i + 3], &rest[at..])
        }
        _ => url.to_string(),
    }
}

/// `s` cut to [`PREVIEW_CHARS`] characters (`...` the last three).
fn cut(s: &str) -> String {
    if s.chars().count() <= PREVIEW_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(PREVIEW_CHARS - 3).collect();
    out.push_str("...");
    out
}

/// JSON text with its secret fields masked, compact; `None` when it does
/// not parse.
fn json_preview(text: &str) -> Option<String> {
    match mask_value("", text.trim().as_bytes()).shown {
        Shown::Json(v) if v.is_object() || v.is_array() => serde_json::to_string(&v).ok(),
        _ => None,
    }
}

/// `k=v&k=v` pairs (undecoded) with secret values masked; `None` when
/// `text` is not shaped like that.
fn form_preview(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    let pairs: Vec<(&str, &str)> = t
        .split('&')
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .collect();
    if pairs.iter().any(|(k, _)| k.is_empty()) || !t.contains('=') {
        return None;
    }
    Some(form_pairs(pairs.into_iter()))
}

fn form_pairs<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    pairs
        .map(|(k, v)| {
            let v = masked_var(k, v, false).value;
            format!("{k}={v}")
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The body's kind and a short preview, secrets masked.
fn body_preview(r: &SavedRequest) -> PreviewBody {
    let body = |kind, preview: String| PreviewBody {
        kind,
        preview: cut(&preview),
    };
    let ct = r.body_content_type.to_ascii_lowercase();
    match r.body_kind {
        BodyKind::None => body("none", String::new()),
        BodyKind::Form => body(
            "form",
            form_pairs(
                r.body_form
                    .iter()
                    .map(|p| (p.key.as_str(), p.value.as_str())),
            ),
        ),
        BodyKind::Multipart => {
            let rows: Vec<(String, String)> = r
                .body_multipart
                .iter()
                .map(|m| {
                    let v = if m.is_file {
                        format!("@{}", m.value)
                    } else {
                        m.value.clone()
                    };
                    (m.name.clone(), v)
                })
                .collect();
            body(
                "form",
                form_pairs(rows.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
            )
        }
        BodyKind::Json => match json_preview(&r.body) {
            Some(p) => body("json", p),
            None => body("text", r.body.clone()),
        },
        BodyKind::Raw | BodyKind::GraphQL => {
            if r.body.trim().is_empty() {
                return body("none", String::new());
            }
            let json_ct = ct.contains("json");
            let form_ct = ct.contains("x-www-form-urlencoded");
            if (json_ct || ct.is_empty())
                && let Some(p) = json_preview(&r.body)
            {
                return body("json", p);
            }
            if (form_ct || ct.is_empty())
                && let Some(p) = form_preview(&r.body)
            {
                return body("form", p);
            }
            body("text", r.body.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (std::path::PathBuf, Arc<dyn KvStore>) {
        let dir = super::super::scratch_dir("curl-import");
        let kv: Arc<dyn KvStore> =
            Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        (dir, kv)
    }

    fn opts(c: Option<&str>, f: Option<&str>, n: Option<&str>, replace: bool) -> CurlImportOpts {
        CurlImportOpts {
            collection: c.map(String::from),
            folder: f.map(String::from),
            name: n.map(String::from),
            replace,
            ..CurlImportOpts::default()
        }
    }

    #[test]
    fn the_options_are_checked_and_tidied() {
        let o = opts(Some(" api "), Some("/a/ b /"), Some(" list "), false)
            .checked()
            .unwrap();
        assert_eq!(o, opts(Some("api"), Some("a/b"), Some("list"), false));
        assert_eq!(
            opts(None, Some(" / "), None, false)
                .checked()
                .unwrap()
                .folder,
            None
        );
        for bad in [
            opts(Some(""), None, None, false),
            opts(Some("a/b"), None, None, false),
            opts(None, Some("a//b"), None, false),
            opts(None, None, Some("  "), false),
        ] {
            assert!(bad.checked().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_name_folder_and_collection_place_the_request() {
        let (dir, kv) = store();
        let cmd = "curl -X POST https://api.example.com/v1/items -d '{\"a\":1}'";
        let done = import_curl(&kv, cmd, &opts(Some("Shop"), Some("a/b"), None, false)).unwrap();
        assert_eq!(done.path, "Shop/a/b/POST /v1/items");
        assert!(done.created_collection);
        // The same folder in another case, the collection too: reused.
        let done = import_curl(
            &kv,
            "curl https://api.example.com/v1/items",
            &opts(Some("shop"), Some("A/B"), Some("list"), false),
        )
        .unwrap();
        assert_eq!(
            (
                done.collection.as_str(),
                done.folder.as_deref(),
                done.path.as_str()
            ),
            ("Shop", Some("a/b"), "Shop/a/b/list")
        );
        assert!(!done.created_collection);
        let c = crate::load_collections(&*kv);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].folders, ["a", "a/b"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_default_name_is_made_unique_a_given_one_is_refused() {
        let (dir, kv) = store();
        let cmd = "curl https://h.test/x";
        let o = CurlImportOpts::default();
        assert_eq!(import_curl(&kv, cmd, &o).unwrap().name, "GET /x");
        assert_eq!(import_curl(&kv, cmd, &o).unwrap().name, "GET /x (2)");
        let named = opts(None, None, Some("get x"), false);
        import_curl(&kv, cmd, &named).unwrap();
        let e = import_curl(&kv, "curl https://h.test/y", &named).unwrap_err();
        assert_eq!(
            e,
            "request `get x` already exists in curl (--replace overwrites it)"
        );
        let done = import_curl(
            &kv,
            "curl https://h.test/y",
            &opts(None, None, Some("GET X"), true),
        )
        .unwrap();
        assert!(done.replaced);
        let c = &crate::load_collections(&*kv)[0];
        let urls: Vec<(&str, &str)> = c
            .requests
            .iter()
            .map(|r| (r.name.as_str(), r.url.as_str()))
            .collect();
        assert_eq!(
            urls,
            [
                ("GET /x", "https://h.test/x"),
                ("GET /x (2)", "https://h.test/x"),
                ("GET X", "https://h.test/y")
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_preview_masks_and_names_the_auth() {
        let p = preview_curl(
            "curl -X POST 'https://u:pw@h.test/login?api_key=k1&page=2' \
             -H 'Authorization: Bearer t0k' -H 'Accept: application/json' \
             -H 'Content-Type: application/json' \
             -d '{\"user\":\"me\",\"password\":\"hunter2\"}'",
            None,
        )
        .unwrap();
        assert_eq!(p.method, "POST");
        // Every credential left out (8.3.1): the URL's user, the header.
        assert_eq!(p.url, "https://h.test/login");
        assert_eq!(p.name, "POST /login");
        assert_eq!(p.auth, None);
        assert_eq!(p.dropped, ["Authorization"]);
        assert_eq!(
            p.query,
            [
                PreviewVar {
                    key: "api_key".into(),
                    value: MASK.into(),
                    masked: true
                },
                PreviewVar {
                    key: "page".into(),
                    value: "2".into(),
                    masked: false
                }
            ]
        );
        assert_eq!(p.headers.len(), 2);
        assert!(!p.headers[0].masked && p.headers[0].key == "Accept");
        assert_eq!(p.body.kind, "json");
        assert_eq!(p.body.preview, r#"{"password":"********","user":"me"}"#);
        assert!(p.masked());
        let text = serde_json::to_string(&p).unwrap();
        for secret in ["k1", "t0k", "hunter2", "pw@"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }

        let p = preview_curl("curl -u me:pw https://h.test/", Some("root")).unwrap();
        assert_eq!((p.auth, p.name.as_str()), (None, "root"));
        assert_eq!(p.dropped, ["Authorization"]);
        assert_eq!(p.body.kind, "none");
        let p = preview_curl("curl -H 'Authorization: Basic eA==' https://h.test/", None).unwrap();
        assert_eq!((p.auth, p.dropped.as_slice()), (None, &["Authorization".to_string()][..]));
        let p = preview_curl("curl -d 'a=1&password=x' https://h.test/f", None).unwrap();
        assert_eq!(p.auth, None);
        assert_eq!(
            (p.body.kind, p.body.preview.as_str()),
            ("form", "a=1&password=********")
        );
        let long = format!("curl -d '{}' https://h.test/t", "word ".repeat(100));
        let p = preview_curl(&long, None).unwrap();
        assert_eq!(p.body.kind, "text");
        assert_eq!(p.body.preview.chars().count(), PREVIEW_CHARS);
        assert!(p.body.preview.ends_with("..."));
        assert!(preview_curl("curl -s", None).is_err());
    }

    /// The `flows` collection: `executeFlow/{{FLOW_ID}}` and
    /// `previewFlow{{FLOW_ID}}` (POST, a JSON body and an `X-Tenant`
    /// header of their own), and a GET.
    fn flows(kv: &Arc<dyn KvStore>) {
        let mut c = Collection {
            name: "flows".into(),
            ..Collection::default()
        };
        for (name, method, url) in [
            ("executeFlow", "POST", "{{BASE}}/executeFlow/{{FLOW_ID}}"),
            ("previewFlow", "POST", "{{BASE}}/previewFlow{{FLOW_ID}}"),
            ("health", "GET", "{{BASE}}/health"),
        ] {
            let mut r = crate::import::blank_request(name, method);
            r.url = url.into();
            if method == "POST" {
                r.body_kind = BodyKind::Json;
                r.body = "{\"flow\": \"{{FLOW_ID}}\"}".into();
                r.headers = vec![crate::import::kv("X-Tenant", "acme", true)];
            }
            c.requests.push(r);
        }
        save_row(&**kv, &c).unwrap();
    }

    fn mopts(entry: Option<&str>, replace: bool) -> CurlImportOpts {
        CurlImportOpts {
            collection: Some("flows".into()),
            entry: entry.map(String::from),
            replace,
            ..CurlImportOpts::default()
        }
    }

    const EXEC: &str = "curl -X POST https://h.test/api/executeFlow/1234 \
        -H 'Authorization: Bearer t0k' -H 'X-Tenant: acme' -H 'X-Trace: on' \
        -H 'Content-Type: application/json' -H 'Cookie: a=b' \
        -d '{\"flow\":\"1234\",\"mode\":\"nightly\"}'";

    /// A matching curl is an entry, not a request: the captured var, the
    /// body that differs, the headers minus the credentials and the ones
    /// the request sends anyway (named in `dropped`); a second curl of
    /// the other request with the same value; `--replace`.
    #[test]
    fn a_matching_curl_is_an_entry_with_its_dropped_headers() {
        let (dir, kv) = store();
        flows(&kv);
        let CurlDone::Entry(e) = import_curl_matched(&kv, EXEC, &mopts(None, false), false).unwrap()
        else {
            panic!("not an entry")
        };
        assert_eq!(e.matched, "flows/executeFlow");
        assert_eq!(e.entry.as_deref(), Some("1234"));
        assert_eq!(e.vars, [("FLOW_ID".to_string(), "1234".to_string())]);
        assert_eq!(e.headers, ["X-Trace"]);
        assert_eq!(e.dropped, ["Authorization", "X-Tenant", "Content-Type", "Cookie"]);
        assert!(e.body && e.created && !e.updated);
        assert_eq!(
            e.detail(),
            "(matches flows/executeFlow; FLOW_ID=1234; 1 header, body)"
        );
        // Same body as the request (its var substituted): no body.
        let same = "curl -X POST https://h.test/previewFlow1234 -d '{\"flow\":\"1234\"}'";
        let CurlDone::Entry(p) =
            import_curl_matched(&kv, same, &mopts(Some("nightly"), false), false).unwrap()
        else {
            panic!("not an entry")
        };
        assert_eq!(p.matched, "flows/previewFlow");
        assert!(!p.body && p.headers.is_empty());
        // No request was added; both are entries of flows.
        let c = &crate::load_collections(&*kv)[0];
        assert_eq!(c.requests.len(), 3);
        let names: Vec<String> = crate::entries::load_for(&*kv, "flows")
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["1234", "nightly"]);
        // A taken name: exit 1 unless --replace.
        assert_eq!(
            import_curl_matched(&kv, EXEC, &mopts(Some("NIGHTLY"), false), false).unwrap_err(),
            CurlError::Failed("entry `nightly` exists in flows (--replace overwrites)".into())
        );
        let CurlDone::Entry(r) =
            import_curl_matched(&kv, EXEC, &mopts(Some("nightly"), true), false).unwrap()
        else {
            panic!("not an entry")
        };
        assert!(r.updated && !r.created);
        let saved = crate::entries::find(&*kv, "flows", "nightly").unwrap();
        assert!(saved.body.unwrap().contains("nightly"));
        assert_eq!(saved.request.as_deref(), Some("flows/executeFlow"));
        assert!(!saved.headers.contains_key("Authorization"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// No captures and no `--entry`: exit 2 for real, but a dry run
    /// answers with no name (exit 0); a dry run never checks a taken name
    /// and saves nothing; `--entry` with no match is exit 1; another
    /// method is a new request (a flow endpoint's is a flow, 8.9); a tie
    /// is exit 1, nothing changed.
    #[test]
    fn dry_runs_refusals_and_the_request_fallback() {
        let (dir, kv) = store();
        flows(&kv);
        let health = "curl https://h.test/health";
        assert_eq!(
            import_curl_matched(&kv, health, &mopts(None, false), false).unwrap_err(),
            CurlError::Usage(
                "the curl matches flows/health but captures nothing - name it with --entry".into()
            )
        );
        let CurlDone::Entry(d) = import_curl_matched(&kv, health, &mopts(None, false), true).unwrap()
        else {
            panic!("not an entry")
        };
        assert_eq!((d.entry, d.created, d.updated), (None, false, false));
        // Dry run with a taken name: no `entry exists`, nothing saved.
        import_curl_matched(&kv, EXEC, &mopts(Some("n"), false), false).unwrap();
        let CurlDone::Entry(d) =
            import_curl_matched(&kv, EXEC, &mopts(Some("n"), false), true).unwrap()
        else {
            panic!("not an entry")
        };
        assert_eq!(d.entry.as_deref(), Some("n"));
        let CurlDone::Entry(d) = import_curl_matched(&kv, EXEC, &mopts(None, false), true).unwrap()
        else {
            panic!("not an entry")
        };
        assert_eq!(d.entry.as_deref(), Some("1234"));
        assert_eq!(crate::entries::load_for(&*kv, "flows").len(), 1);
        // `--entry` with no match.
        assert_eq!(
            import_curl_matched(&kv, "curl https://h.test/nope/1", &mopts(Some("x"), false), false)
                .unwrap_err(),
            CurlError::Failed("the curl matches no request of flows".into())
        );
        // 8.9: a flow endpoint with another method is still a flow (of
        // the template); another method on any other request is a request.
        let CurlDone::Entry(f) = import_curl_matched(
            &kv,
            "curl -X PUT https://h.test/executeFlow/1",
            &mopts(None, false),
            true,
        )
        .unwrap() else {
            panic!("not a flow")
        };
        assert_eq!(
            (f.matched.as_str(), f.entry.as_deref()),
            ("flows/executeFlow", Some("1"))
        );
        let put = "curl -X PUT https://h.test/health";
        assert_eq!(
            import_curl_matched(&kv, put, &mopts(None, false), true).unwrap(),
            CurlDone::WouldAddRequest {
                collection: "flows".into(),
                created_collection: false,
                near: None,
            }
        );
        let CurlDone::Request(r) = import_curl_matched(&kv, put, &mopts(None, false), false).unwrap()
        else {
            panic!("not a request")
        };
        assert_eq!(r.path, "flows/PUT /health");
        // A tie.
        let mut c = crate::load_collections(&*kv).remove(0);
        let mut twin = c.requests[0].clone();
        twin.name = "twin".into();
        twin.url = "{{BASE}}/executeFlow/{{OTHER}}".into();
        c.requests.push(twin);
        save_row(&*kv, &c).unwrap();
        assert_eq!(
            import_curl_matched(&kv, EXEC, &mopts(None, false), false).unwrap_err(),
            CurlError::Failed(
                "the curl matches flows/executeFlow and flows/twin - pass --name to import it as a request"
                    .into()
            )
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Bruno / httpsnippet / Postman / Insomnia curls: `--url` (spaced,
    /// quoted, `=`), `--request=`, `--header=`, combined short flags,
    /// an attached `-XPUT`, `--globoff`, `--url-query`, CRLF lines.
    #[test]
    fn the_long_forms_other_clients_write_are_read() {
        let bruno = "curl --request POST \\\n  --url https://api.example.com/executeFlow/123 \\\n  --header 'content-type: application/json' \\\n  --data '{\"a\":1}'";
        let r = curl_request(bruno).unwrap();
        assert_eq!((r.method.as_str(), r.url.as_str()), ("POST", "https://api.example.com/executeFlow/123"));
        assert_eq!(r.body, "{\"a\":1}");
        let r = curl_request("curl --url 'https://h.test/x?a=1' --request=PUT --header='X-A: 1'").unwrap();
        assert_eq!((r.method.as_str(), r.url.as_str()), ("PUT", "https://h.test/x"));
        assert_eq!(r.params[0].key, "a");
        assert_eq!(r.headers[0].key, "X-A");
        let r = curl_request("curl --url=https://h.test/y").unwrap();
        assert_eq!(r.url, "https://h.test/y");
        let r = curl_request("curl -sSLk -XDELETE --globoff --compressed https://h.test/z").unwrap();
        assert_eq!((r.method.as_str(), r.url.as_str()), ("DELETE", "https://h.test/z"));
        assert!(r.follow_redirects);
        let r = curl_request("curl --location --http1.1 -g 'https://h.test/q' --url-query b=2 -d '-x'").unwrap();
        assert_eq!(r.url, "https://h.test/q");
        assert_eq!(r.params[0].key, "b");
        assert_eq!(r.body, "-x");
        let crlf = "curl --request GET \\\r\n  --url https://h.test/c \\\r\n  --header 'Accept: */*'";
        assert_eq!(curl_request(crlf).unwrap().url, "https://h.test/c");
        let r = curl_request("curl -I https://h.test/h").unwrap();
        assert_eq!(r.method, "HEAD");
        let r = curl_request("curl -b 'a=1; b=2' https://h.test/k").unwrap();
        assert_eq!((r.headers[0].key.as_str(), r.headers[0].value.as_str()), ("Cookie", "a=1; b=2"));
    }

    /// No credential is ever imported (8.3.1): `Authorization` in any
    /// case, `Proxy-Authorization`, `-u`, `--oauth2-bearer`, `-U`, a URL's
    /// user - into a request (saved and dry run) and an entry, each named
    /// once in `dropped`; the stored row holds none of them.
    #[test]
    fn credentials_are_left_out_and_named() {
        let (_dir, kv) = store();
        let cmd = "curl --url 'https://u:pw1@h.test/a' -u me:pw2 --oauth2-bearer tok3 \
            -U px:pw4 -H 'authorization: Bearer tok5' -H 'PROXY-AUTHORIZATION: Basic pw6' \
            -H 'X-Keep: 1'";
        let (r, dropped) = curl_request_kept(cmd).unwrap();
        assert_eq!(dropped, ["Authorization", "Proxy-Authorization"]);
        assert_eq!(r.url, "https://h.test/a");
        assert_eq!(r.auth.kind, AuthKind::None);
        assert_eq!(r.headers.len(), 1);
        let done = import_curl(&kv, cmd, &CurlImportOpts::default()).unwrap();
        assert_eq!(done.dropped, ["Authorization", "Proxy-Authorization"]);
        let stored = String::from_utf8(
            kv.get(crate::TREE_COLLECTIONS, done.collection.as_bytes()).unwrap().unwrap(),
        )
        .unwrap();
        for secret in ["pw1", "pw2", "tok3", "pw4", "tok5", "pw6", "cHg6cHc0"] {
            assert!(!stored.contains(secret), "{secret} in {stored}");
        }
        let CurlDone::WouldAddRequest { .. } =
            import_curl_matched(&kv, "curl -H 'Authorization: x' https://h.test/new", &mopts(None, false), true).unwrap()
        else {
            panic!("not a would-add")
        };
        // The entry path names `-u` too, before the request's own headers.
        flows(&kv);
        let CurlDone::Entry(e) = import_curl_matched(
            &kv,
            "curl -u a:b -X POST https://h.test/api/executeFlow/77 -H 'X-Tenant: acme'",
            &mopts(None, false),
            true,
        )
        .unwrap() else {
            panic!("not an entry")
        };
        assert_eq!(e.dropped, ["Authorization", "X-Tenant"]);
    }

}
