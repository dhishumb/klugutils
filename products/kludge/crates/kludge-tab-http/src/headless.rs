//! The tab without a terminal, one request at a time: what `kludge http
//! ls | show | send | token | curl | code | hurl | history | providers` answer
//! (kludge-core's `http_cmd.rs` prints it). Each builds an [`HttpTab`]
//! over the store ([`open_tab`], shared with [`crate::run_headless`]),
//! loads the profile, finds the request by its `collection/folder/name`
//! path and goes through the tab's own code: [`HttpTab::load_request`]
//! puts it in the live fields, `live_job` snapshots it exactly as a send
//! from the tab would (inheritance, `{{KEY}}`, the preset, scripts,
//! checks) and `execute` runs it - there is no second request builder.
//!
//! Nothing is written back except what a tab send writes on its own
//! worker: a token preset's / manual OAuth config's token into the shared
//! cache (`http/oauth_tokens`), and [`send_headless`] records the send in
//! the history (`http/history`, as `'` lists it). No cookie jar, profile,
//! collection or request-strip write: `--var` and `--provider` change the
//! request in memory only.

use std::path::PathBuf;
use std::sync::Arc;

use kludge_config::ProvidersConfig;
use kludge_storage::{EnvVar, KvStore, SHARED_PROFILE, is_secret_key, mask_query};
use kludge_tab_api::{SessionCtx, ValkeyReader};
use serde::Serialize;
use tokio::runtime::Handle;

use crate::codegen::{self, Body};
use crate::history::{self, HistoryEntry};
use crate::{AuthKind, HttpTab, SendMsg, apply_vars, oauth};

/// What every headless call starts from.
#[derive(Clone, Default)]
pub struct HeadlessReq {
    /// The HTTP profile (`{{KEY}}`, its `[env]` part for scripts); empty =
    /// `local`. Any case.
    pub profile: String,
    /// Relative paths (scripts' `bru.cwd()`, a data file) resolve here.
    pub cwd: PathBuf,
    /// `[http.providers]`: the shared variable, and the providers verbs.
    pub providers: Option<ProvidersConfig>,
    /// The providers' Valkey (kludge-core's `CloudValkeyReader`); `None`
    /// in a build without the Cloud addon.
    pub valkey: Option<Arc<dyn ValkeyReader>>,
    /// `--var K=V`: over the profile's `[http]` part, in memory.
    pub vars: Vec<(String, String)>,
    /// `[http] history_body_kb` (`None`: the tab's default).
    pub history_body_kb: Option<usize>,
    /// `--entry <name>` (8.1): the collection's entry applied to the
    /// request once it is loaded - its vars over the profile's (under
    /// `--var`), its body and headers - before `--edit`.
    pub entry: Option<String>,
}

/// A tab over `kv` with `req`'s profile loaded (and made the session's
/// child env), `[http.providers]` and the Valkey reader handed over and
/// `--var`s applied. Nothing is written.
pub(crate) fn open_tab(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
) -> Result<HttpTab, String> {
    let ctx = SessionCtx::new(req.cwd.clone(), String::new());
    let mut tab = HttpTab::new(kv, rt, &ctx);
    if let Some(r) = &req.valkey {
        tab = tab.with_valkey(r.clone());
    }
    let profile = match req.profile.trim() {
        "" => kludge_storage::DEFAULT_PROFILES[0].to_string(),
        p => kludge_storage::normalize_profile_name(p),
    };
    tab.load_profiles_now(&profile)?;
    // Scripts get the profile's `[env]` part, as in a session.
    if let Ok(Some(p)) = tab.env_store.load(&profile) {
        ctx.set_child_env(p.child_env());
    }
    if let Some(p) = &req.providers {
        tab.providers_fill_headless(p);
    }
    if let Some(kb) = req.history_body_kb {
        tab.history_body_kb = kb;
    }
    tab.cli_entry = req.entry.clone();
    tab.cli_var_keys = req.vars.iter().map(|(k, _)| k.clone()).collect();
    if let Some(e) = tab.active_env.and_then(|i| tab.envs.get_mut(i)) {
        for (k, v) in &req.vars {
            match e.http.iter_mut().find(|x| x.key == *k) {
                Some(x) => {
                    x.value = v.clone();
                    x.placeholder = false;
                }
                None => e.http.push(EnvVar::new(k, v)),
            }
        }
    }
    Ok(tab)
}

impl HttpTab {
    /// The request at `path` (`collection/folder/name`, `collection/name`;
    /// the collection as `kludge http run` finds it, then the rest
    /// exact, then in any case): `(collection, request)`.
    pub(crate) fn request_of_path(&self, path: &str) -> Result<(usize, usize), String> {
        let t = path.trim().trim_matches('/');
        let col = self.collection_of_path(t)?;
        let c = &self.collections[col];
        let rest = t[c.name.len().min(t.len())..].trim_start_matches('/');
        if rest.is_empty() {
            return Err(format!("`{t}` is a collection: name a request in it"));
        }
        let full: Vec<String> = c.requests.iter().map(request_rel).collect();
        let found = full
            .iter()
            .position(|f| f == rest)
            .or_else(|| full.iter().position(|f| f.eq_ignore_ascii_case(rest)));
        match found {
            Some(i) => Ok((col, i)),
            None => {
                let mut names: Vec<&str> = full.iter().map(String::as_str).take(10).collect();
                if full.len() > 10 {
                    names.push("...");
                }
                Err(format!(
                    "no request `{rest}` in {} (there are: {})",
                    c.name,
                    names.join(", ")
                ))
            }
        }
    }

    /// Put request `path` in the live fields, as `Enter` in the tree does,
    /// then the `--entry` (when one was given) over it.
    pub(crate) fn load_path(&mut self, path: &str) -> Result<(usize, usize), String> {
        let (col, req) = self.request_of_path(path)?;
        self.load_request(col, req);
        if let Some(name) = self.cli_entry.clone() {
            let e = self.entry_for(col, req, &name)?;
            self.apply_entry_live(&e);
        }
        Ok((col, req))
    }

    /// The values `show` masks: every non-empty value of a secret var
    /// (flagged, or by the key rule) of the active profile and `shared`,
    /// and of the collection's vars; longest first.
    pub(crate) fn secret_values(&self, col: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in self.envs.iter().filter(|e| {
            e.name == SHARED_PROFILE || Some(e.name.as_str()) == self.active_env_name_opt()
        }) {
            for v in e.http.iter().chain(e.env.iter()) {
                if v.is_masked() {
                    out.push(v.value.clone());
                }
            }
        }
        if let Some(c) = self.collections.get(col) {
            for v in &c.vars {
                if (v.secret || is_secret_key(&v.key)) && !v.value.is_empty() {
                    out.push(v.value.clone());
                }
            }
        }
        // An entry's secret vars (8.1).
        for (k, v) in &self.entry_vars {
            if is_secret_key(k) && !v.is_empty() {
                out.push(v.clone());
            }
        }
        out.sort_by_key(|s| std::cmp::Reverse(s.len()));
        out.dedup();
        out
    }

    fn active_env_name_opt(&self) -> Option<&str> {
        self.active_env
            .and_then(|i| self.envs.get(i))
            .map(|e| e.name.as_str())
    }
}

/// `folder/name` (or `name` at the root) of a request in its collection.
pub(crate) fn request_rel(r: &crate::SavedRequest) -> String {
    if r.folder.is_empty() {
        r.name.clone()
    } else {
        format!("{}/{}", r.folder, r.name)
    }
}

/// `kludge http entries <collection|path>` (8.1): a request path
/// (resolved as `http show` resolves it, tried first) gives the entries
/// that apply to it, a collection (exact, then any case) all of its
/// entries, by name. No profile is read.
pub fn entries_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    target: &str,
) -> Result<Vec<crate::entries::Entry>, String> {
    let tab = HttpTab::new(kv.clone(), rt, &SessionCtx::default());
    let t = target.trim().trim_matches('/');
    let as_request = tab.request_of_path(t);
    if let Ok((col, req)) = as_request {
        let c = &tab.collections[col];
        let r = &c.requests[req];
        let path = format!("{}/{}", c.name, request_rel(r));
        return Ok(crate::entries::load_for(&*kv, &c.name)
            .into_iter()
            .filter(|e| e.applies_to(r, &path))
            .collect());
    }
    let col = tab
        .collections
        .iter()
        .position(|c| c.name == t)
        .or_else(|| {
            tab.collections
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(t))
        });
    match (col, as_request) {
        (Some(i), _) => Ok(crate::entries::load_for(&*kv, &tab.collections[i].name)),
        (None, Err(e)) if t.contains('/') && !e.starts_with("no collection") => Err(e),
        (None, _) => {
            let names: Vec<&str> = tab.collections.iter().map(|c| c.name.as_str()).collect();
            Err(format!("no collection `{t}` (there are: {})", names.join(", ")))
        }
    }
}

/// One `kludge http ls` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RequestRow {
    pub method: String,
    /// `collection/folder/name`.
    pub path: String,
    /// As stored (`{{KEY}}` kept).
    pub url: String,
    /// The collection's name.
    pub collection: String,
    /// `a/b`, `None` at the collection's root.
    pub folder: Option<String>,
    /// The request's name - it may hold a `/` (`POST /v1/items`), so a
    /// client reads these three, never splits `path`.
    pub name: String,
}

/// The requests under `target` (`""` = every collection; `collection` or
/// `collection/folder`) in the tree's order: each folder's subfolders
/// first, then its requests. No profile is read.
pub fn list_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    target: &str,
) -> Result<Vec<RequestRow>, String> {
    let tab = HttpTab::new(kv, rt, &SessionCtx::default());
    let scopes: Vec<(usize, String)> = if target.trim().trim_matches('/').is_empty() {
        (0..tab.collections.len())
            .map(|i| (i, String::new()))
            .collect()
    } else {
        match tab.resolve_run_target(target)? {
            crate::tree::TreeTarget::Collection(i) => vec![(i, String::new())],
            crate::tree::TreeTarget::Folder(i, f) => vec![(i, f)],
            crate::tree::TreeTarget::Request(i, _) => vec![(i, String::new())],
        }
    };
    let mut out = Vec::new();
    for (col, root) in scopes {
        let c = &tab.collections[col];
        for i in crate::runner::requests_in_order(c, &root) {
            let r = &c.requests[i];
            out.push(RequestRow {
                method: r.method.to_ascii_uppercase(),
                path: format!("{}/{}", c.name, request_rel(r)),
                url: r.url.clone(),
                collection: c.name.clone(),
                folder: (!r.folder.is_empty()).then(|| r.folder.clone()),
                name: r.name.clone(),
            });
        }
    }
    Ok(out)
}

/// A request as `kludge http show` prints it: what a send puts on the
/// wire, `{{KEY}}` resolved.
#[derive(Clone, Debug, Serialize)]
pub struct ShownRequest {
    pub method: String,
    /// With the query.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The body as sent (a form urlencoded, a multipart part per line).
    pub body: String,
    /// The token preset a send would take its `Bearer` from.
    pub preset: Option<String>,
    /// The HTTP profile it resolved against.
    pub profile: String,
    /// Secret values were masked.
    pub masked: bool,
    /// The fields `send --edit -` reads, unresolved (`{{KEY}}` kept) and
    /// masked unless `reveal` (7.3): what Pluck edits.
    pub edit: crate::request_edit::EditableRequest,
    /// The `--entry` applied (8.1); left out of the JSON without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
}

/// What a mask leaves of a secret.
const SHOW_MASK: &str = kludge_storage::MASK;

/// Request `path` as a send would put it on the wire (`codegen::resolve`
/// over the tab's `live_job`), secrets masked unless `reveal`: the values
/// of secret vars wherever they appear, `Authorization` credentials, any
/// header or query value whose name looks secret, and the body's secrets
/// by `history show`'s rule ([`masked_body`]: a JSON body's secret-named
/// fields in place, any other body through `mask_text`).
pub fn show_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    path: &str,
    reveal: bool,
) -> Result<ShownRequest, String> {
    let mut tab = open_tab(kv, rt, req)?;
    let (col, _) = tab.load_path(path)?;
    let secrets = tab.secret_values(col);
    let edit = tab.editable_request(&secrets, reveal);
    let job = tab.live_job();
    let r = codegen::resolve(&job.state, &job.env_vars, &job.cookies);
    let preset = job.preset.as_ref().map(|p| match p {
        Ok(cfg) => cfg.name().to_string(),
        Err(_) => tab.auth.preset.clone(),
    });
    let mut shown = ShownRequest {
        method: r.method.clone(),
        url: r.url.clone(),
        headers: r.headers.clone(),
        body: body_text(&r.body),
        preset,
        profile: tab.active_env_name().to_string(),
        masked: !reveal,
        edit,
        entry: req.entry.clone(),
    };
    if !reveal {
        let m = |s: &str| mask_values(s, &secrets);
        shown.url = mask_query(&m(&shown.url));
        shown.body = masked_body(&m(&shown.body)).0;
        for (k, v) in &mut shown.headers {
            *v = masked_header(k, v).unwrap_or_else(|| m(v));
        }
    }
    Ok(shown)
}

/// Header `name: value`'s value as `show` and `history show` print it,
/// when it is a secret (`kludge_storage::is_secret_header`: a credential
/// header - `Authorization`, `Proxy-Authorization`, `Cookie`,
/// `Set-Cookie` - or a secret-looking name, the DB view's rule): masked,
/// an `Authorization` / `Proxy-Authorization` keeping its scheme (`Bearer
/// ********`). `None`: it shows as it is.
pub(crate) fn masked_header(name: &str, value: &str) -> Option<String> {
    if value == SHOW_MASK || !kludge_storage::is_secret_header(name, value) {
        return None;
    }
    let auth = name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization");
    Some(match value.split_once(' ') {
        Some((scheme, _)) if auth => format!("{scheme} {SHOW_MASK}"),
        _ => SHOW_MASK.to_string(),
    })
}

/// A header value as the tab's chat context sends it: [`masked_header`]'s
/// rule, else the value with any secret shape in it masked (`mask_text`:
/// a JWT, a `Bearer` token).
pub(crate) fn chat_masked_header(name: &str, value: &str) -> String {
    masked_header(name, value).unwrap_or_else(|| kludge_storage::mask_text(value).0)
}

/// A URL as the chat context sends it: its secret query values
/// ([`mask_query`]) and any other secret shape (`mask_text`: a
/// `user:password@`, a signature parameter) masked.
pub(crate) fn chat_masked_url(url: &str) -> String {
    kludge_storage::mask_text(&mask_query(url)).0
}

/// A query parameter as the chat context sends it: masked when its name
/// is a secret's (a header's rule, or a query credential like `sig` /
/// `code`).
pub(crate) fn chat_masked_param(key: &str, value: &str) -> String {
    let probe = format!("?{key}=v");
    if kludge_storage::is_secret_header(key, value)
        || (!value.is_empty() && mask_query(&probe) != probe)
    {
        SHOW_MASK.to_string()
    } else {
        kludge_storage::mask_text(value).0
    }
}

/// A body (request or response) as `history show` prints it, with its
/// secrets masked, and whether any was. JSON by `kludge_storage::
/// mask_value`'s rule (the DB view's: a non-empty string under a
/// secret-looking key, a `{key, value}` row by the var rule), each hidden
/// string replaced where it stands, so the body keeps its layout and key
/// order (re-printed pretty only when a hidden string's text cannot be
/// found as written); anything else by `kludge_storage::mask_text` (`key=value`
/// pairs, credential headers, a `Bearer` token, a URL's password).
pub(crate) fn masked_body(body: &str) -> (String, bool) {
    masked_body_keeping(body, |_| false)
}

/// [`masked_body`], a JSON string for which `keep` is true left as it is
/// (`show --json`'s `edit`: a `{{KEY}}` placeholder is not a secret).
pub(crate) fn masked_body_keeping(body: &str, keep: fn(&str) -> bool) -> (String, bool) {
    let Some((mut hidden, masked)) = json_secrets(body) else {
        return kludge_storage::mask_text(body);
    };
    hidden.retain(|s| !keep(s));
    if hidden.is_empty() {
        return (body.to_string(), false);
    }
    let pretty = || serde_json::to_string_pretty(&masked).unwrap_or_default();
    let with = serde_json::to_string(SHOW_MASK).unwrap_or_default();
    let mut out = body.to_string();
    for s in &hidden {
        let enc = serde_json::to_string(s).unwrap_or_default();
        match replace_json_values(&out, &enc, &with) {
            Some(o) => out = o,
            None => return (pretty(), true),
        }
    }
    if serde_json::from_str::<serde_json::Value>(&out).is_err() {
        return (pretty(), true);
    }
    (out, true)
}

/// A JSON `body`'s secrets by `mask_value`'s rule: the strings it hides
/// (longest first) and the masked document; `None` when `body` is not
/// JSON.
fn json_secrets(body: &str) -> Option<(Vec<String>, serde_json::Value)> {
    let original = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let m = kludge_storage::mask_value(kludge_storage::HTTP_HISTORY_BODY_TABLE, body.as_bytes());
    let kludge_storage::Shown::Json(masked) = m.shown else {
        return None;
    };
    let mut hidden = Vec::new();
    if m.masked {
        hidden_strings(&original, &masked, &mut hidden);
        hidden.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        hidden.dedup();
    }
    Some((hidden, masked))
}

/// The strings of `original` that are [`SHOW_MASK`] in `masked` (the
/// same document after `mask_value`).
fn hidden_strings(original: &serde_json::Value, masked: &serde_json::Value, out: &mut Vec<String>) {
    use serde_json::Value;
    match (original, masked) {
        (Value::String(a), Value::String(b)) if b == SHOW_MASK && a != SHOW_MASK => {
            out.push(a.clone())
        }
        (Value::Array(a), Value::Array(b)) => {
            for (x, y) in a.iter().zip(b) {
                hidden_strings(x, y, out);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            for (k, x) in a {
                if let Some(y) = b.get(k) {
                    hidden_strings(x, y, out);
                }
            }
        }
        _ => {}
    }
}

/// `text` (JSON) with every `enc` (a JSON string token, quotes included)
/// that is a value - not an object key, followed by `:` - replaced by
/// `with`; `None` when no value occurrence is there.
pub(crate) fn replace_json_values(text: &str, enc: &str, with: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut found = false;
    while let Some(i) = rest.find(enc) {
        let after = &rest[i + enc.len()..];
        let is_key = after.trim_start().starts_with(':');
        out.push_str(&rest[..i]);
        out.push_str(if is_key { enc } else { with });
        found |= !is_key;
        rest = after;
    }
    out.push_str(rest);
    found.then_some(out)
}

/// `url` with its secrets masked (`mask_query`), and whether one was.
fn masked_url(url: &str) -> (String, bool) {
    let out = mask_query(url);
    let masked = out != url;
    (out, masked)
}

/// A resolved body as text.
fn body_text(b: &Body) -> String {
    match b {
        Body::None => String::new(),
        Body::Text(t) => t.clone(),
        Body::Form(pairs) => serde_urlencoded::to_string(pairs).unwrap_or_default(),
        Body::Multipart(parts) => parts
            .iter()
            .map(|(k, v, file)| {
                if *file {
                    format!("{k}=@{v}")
                } else {
                    format!("{k}={v}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// `s` with every secret value in `secrets` (longest first) masked.
pub(crate) fn mask_values(s: &str, secrets: &[String]) -> String {
    let mut out = s.to_string();
    for v in secrets {
        out = out.replace(v.as_str(), SHOW_MASK);
    }
    out
}

/// One check (an `Assert` line or a script `test`) of a send.
#[derive(Clone, Debug, Serialize)]
pub struct CheckRow {
    pub line: String,
    pub pass: bool,
    pub detail: String,
}

/// A finished `kludge http send`.
#[derive(Clone, Debug, Serialize)]
pub struct SendOutcome {
    pub method: String,
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub elapsed_ms: u128,
    pub size_bytes: usize,
    pub headers: Vec<(String, String)>,
    /// The body as received (lossy UTF-8; cut at the tab's 16 MB limit).
    pub body: String,
    pub truncated: bool,
    pub checks: Vec<CheckRow>,
    /// The history entry the send was recorded as (`kludge http history
    /// show <id>`).
    pub history_id: Option<i64>,
    /// `provider <name>: body from ...` when `--provider` filled it.
    pub provider: Option<String>,
    /// Pre / post script output, a refreshed or failed token (stderr).
    pub notes: Vec<String>,
    /// The body pretty-printed when it is JSON (a terminal shows this).
    #[serde(skip)]
    pub pretty: Option<String>,
}

/// Send request `path` through the tab's own pipeline (scripts, the token
/// preset or OAuth refresh, checks), first filling its body from provider
/// `provider` (its saved entry, else its Valkey schema - the providers
/// row's `Enter`) when one is named. The send is recorded in the history;
/// nothing else is written. `Err`: the request could not be sent (a bad
/// path, a failed token, a refused connection).
pub fn send_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    path: &str,
    provider: Option<&str>,
) -> Result<SendOutcome, String> {
    send_edited_headless(kv, rt, req, path, provider, None).map_err(SendError::into_message)
}

/// Why [`send_edited_headless`] sent nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The edit does not apply to the request (a usage error: exit 2); the
    /// problem line (`request_edit::problem`).
    Edit(String),
    /// The request could not be sent (exit 1).
    Send(String),
}

impl SendError {
    /// The message, whichever it is.
    pub fn into_message(self) -> String {
        match self {
            Self::Edit(m) | Self::Send(m) => m,
        }
    }
}

/// [`send_headless`] with `edit` applied to the request after the
/// provider's fill and before `{{KEY}}` resolves (`request_edit`'s rules;
/// nothing saved, the history row records what was sent).
pub fn send_edited_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    path: &str,
    provider: Option<&str>,
    edit: Option<&crate::request_edit::RequestEdit>,
) -> Result<SendOutcome, SendError> {
    let mut tab = open_tab(kv, rt.clone(), req).map_err(SendError::Send)?;
    let (col, _) = tab.load_path(path).map_err(SendError::Send)?;
    let mut provider_note = None;
    if let Some(name) = provider {
        let (body, header, source) = tab.provider_body_blocking(name).map_err(SendError::Send)?;
        tab.apply_provider_body_to(col, body, header, false);
        provider_note = Some(format!("provider {name}: body from the {source}"));
    }
    if let Some(e) = edit {
        tab.apply_edit(col, e).map_err(SendError::Edit)?;
    }
    if crate::METHODS[tab.method_idx] == "WS" {
        return Err(SendError::Send(
            "a WebSocket request: open it in the HTTP tab".into(),
        ));
    }
    let job = tab.send_job();
    let mut notes: Vec<String> = job
        .conn
        .notes
        .iter()
        .map(|n| format!("profile {n} (ignored)"))
        .collect();
    let msg = rt.block_on(crate::execute(job, None));
    let script_notes = |pre: &crate::ScriptOutput, post: &crate::ScriptOutput| {
        let mut out = Vec::new();
        for (phase, s) in [("pre-request", pre), ("post-response", post)] {
            for line in s.stdout.lines().chain(s.stderr.lines()) {
                out.push(format!("{phase}: {line}"));
            }
        }
        out
    };
    match msg {
        SendMsg::Done {
            response,
            pre_log,
            post_log,
            oauth,
            ..
        } => {
            notes.extend(script_notes(&pre_log, &post_log));
            if let Some((_, Err(e))) = &oauth {
                notes.push(format!("token refresh failed: {e}"));
            }
            let history_id = tab.append_history(&response);
            let pretty = crate::json::pretty(&response.body).map(|p| p.text);
            Ok(SendOutcome {
                method: response.method,
                // As sent (the history row keeps it whole); shown masked.
                url: mask_query(&response.url),
                status: response.status,
                status_text: response.status_text,
                elapsed_ms: response.elapsed_ms,
                size_bytes: response.size_bytes,
                headers: response.headers,
                body: response.body,
                truncated: response.truncated,
                checks: response
                    .checks
                    .into_iter()
                    .map(|c| CheckRow {
                        line: c.line,
                        pass: c.pass,
                        detail: c.detail,
                    })
                    .collect(),
                history_id,
                provider: provider_note,
                notes,
                pretty,
            })
        }
        SendMsg::Error {
            message,
            pre_log,
            post_log,
            ..
        } => {
            let mut lines = script_notes(&pre_log, &post_log);
            lines.push(message);
            Err(SendError::Send(lines.join("\n")))
        }
        SendMsg::Head { .. } | SendMsg::Chunk(_) => Err(SendError::Send("send: no answer".into())),
    }
}

/// Where `kludge http token`'s token came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenSource {
    /// The shared cache (`http/oauth_tokens`), still good.
    Cache,
    /// Fetched now (and cached).
    Fetched,
    /// The request's own (a Bearer token, a manual OAuth token still good).
    Request,
}

/// A bearer token for a request.
#[derive(Clone, Serialize)]
pub struct TokenOutcome {
    pub token: String,
    pub source: TokenSource,
    /// Unix seconds; 0 = unknown.
    pub expires_at: i64,
    /// The token preset it came from.
    pub preset: Option<String>,
}

impl std::fmt::Debug for TokenOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenOutcome")
            .field("token", &kludge_oauth::MASK)
            .field("source", &self.source)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// The bearer token request `path`'s auth produces, as a send would get
/// it: its token preset's (`preset_token`: the cached one while good,
/// else fetched and cached), a manual OAuth 2.0 config's (`fresh_manual`:
/// the request's own while good and this profile's user's, the shared
/// cache, else fetched), or a Bearer auth's value. No request is sent.
pub fn token_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    path: &str,
) -> Result<TokenOutcome, String> {
    let mut tab = open_tab(kv, rt.clone(), req)?;
    tab.load_path(path)?;
    token_of_job(&rt, &tab.live_job())
}

/// The token preset `prefix`'s token (any case), exactly as a request
/// using it gets it: the same resolution (`preset_config_for` over the
/// profile, `--var`s applied), cache key, cache and in-flight lock as
/// [`token_headless`] and the tab. An unknown prefix is an error naming
/// the profile's presets. No request is sent.
pub fn token_preset_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    prefix: &str,
) -> Result<TokenOutcome, String> {
    let tab = open_tab(kv, rt.clone(), req)?;
    let found = tab.discovered_presets();
    let want = kludge_oauth::normalize_prefix(prefix);
    let Some(p) = found
        .iter()
        .find(|p| want.as_deref() == Some(p.prefix.as_str()))
    else {
        return Err(format!(
            "no token preset `{prefix}` in profile {}: {}",
            tab.env_active,
            preset_list(&found)
        ));
    };
    let cfg = match tab.preset_config_for(&p.prefix) {
        Some(c) => c?,
        None => return Err(format!("no token preset `{prefix}`")),
    };
    preset_outcome(&rt, &cfg, tab.kv.clone())
}

/// The auth `kludge http import <url>` fetches with: none, a token
/// preset's token (`--preset`), or a token read from stdin (`--token -`).
/// The `Debug` never shows the token.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum UrlAuth {
    #[default]
    None,
    /// A preset prefix (any case).
    Preset(String),
    /// A bearer token.
    Token(String),
}

impl std::fmt::Debug for UrlAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Preset(p) => f.debug_tuple("Preset").field(p).finish(),
            Self::Token(_) => f.write_str("Token(<given>)"),
        }
    }
}

/// Find the OpenAPI 3 definition `url` leads to (`import::url::discover`)
/// over `req`'s profile's connection settings (`_proxy`, `_tls_verify`,
/// the certificates; `Conn::resolve`), with `auth`'s token as `Bearer` on
/// the URL's origin - a preset's through [`token_preset_headless`]'s path
/// (the cache, else fetched). Nothing is written but a preset's token in
/// the token cache.
pub fn fetch_definition_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    url: &str,
    auth: &UrlAuth,
) -> Result<crate::import::url::Fetched, crate::import::url::FetchError> {
    use crate::import::url::{FetchError, discover};
    let token = match auth {
        UrlAuth::None => None,
        UrlAuth::Preset(p) => Some(
            token_preset_headless(kv.clone(), rt.clone(), req, p)
                .map_err(FetchError::Failed)?
                .token,
        ),
        UrlAuth::Token(t) => Some(t.clone()),
    };
    let tab = open_tab(kv, rt.clone(), req).map_err(FetchError::Failed)?;
    let conn = tab.conn_for(
        crate::default_timeout_ms(),
        true,
        crate::default_max_redirects(),
    );
    let client = conn.client().map_err(FetchError::Failed)?;
    rt.block_on(discover(&client, url, token.as_deref()))
}

/// `the presets are A, B` / `it defines no token preset`.
pub(crate) fn preset_list(found: &[kludge_oauth::PresetId]) -> String {
    if found.is_empty() {
        "it defines no token preset (<PREFIX>_OAUTH_CLIENT_ID ...)".into()
    } else {
        let names: Vec<&str> = found.iter().map(|p| p.prefix.as_str()).collect();
        format!("the presets are {}", names.join(", "))
    }
}

/// A token preset the profile defines, as `kludge http presets` lists
/// it: never a secret, a token or a full URL.
#[derive(Clone, Debug, Serialize)]
pub struct PresetInfo {
    pub prefix: String,
    /// The display name (`_OAUTH_NAME`, else the prefix title-cased).
    pub name: String,
    /// `client_credentials` / `password`; empty when the preset does not
    /// resolve.
    pub grant: String,
    /// The token endpoint's host (no scheme, user, port or path; `{{KEY}}`
    /// resolved); empty when it does not resolve.
    pub host: String,
    /// The cached token's expiry (Unix seconds) while it is still good; 0
    /// when none is cached.
    pub expires_at: i64,
    /// Why the preset cannot be used (`preset JWT: set JWT_OAUTH_CLIENT_ID
    /// in the HTTP profile`), for a stderr note.
    #[serde(skip)]
    pub problem: Option<String>,
}

/// Every token preset `req`'s profile defines, in the order the tab's
/// picker shows them (`kludge_oauth::discover`), with its cached token's
/// expiry. Reads the token cache only: nothing is fetched or written.
pub fn presets_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
) -> Result<Vec<PresetInfo>, String> {
    let tab = open_tab(kv, rt, req)?;
    let vars = tab.active_env_vars_map();
    let now = crate::now_secs();
    Ok(tab
        .discovered_presets()
        .into_iter()
        .map(|p| {
            let mut info = PresetInfo {
                prefix: p.prefix.clone(),
                name: p.name.clone(),
                grant: String::new(),
                host: String::new(),
                expires_at: 0,
                problem: None,
            };
            match tab.preset_config_for(&p.prefix) {
                Some(Ok(cfg)) => {
                    info.grant = cfg.grant().grant_type().to_string();
                    info.host = url_host(&apply_vars(cfg.url(), &vars));
                    info.expires_at = oauth::cached_token(&*tab.kv, &cfg.cache_key())
                        .filter(|t| t.still_good(now))
                        .map_or(0, |t| t.expires_at);
                }
                Some(Err(e)) => info.problem = Some(e),
                None => {}
            }
            info
        })
        .collect())
}

/// `url`'s host alone: no scheme, user info, port, path or query; empty
/// when a `{{KEY}}` is left in it.
pub(crate) fn url_host(url: &str) -> String {
    if url.contains("{{") {
        return String::new();
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    host.to_string()
}

/// The preset `cfg`'s token through the shared cache and lock
/// ([`oauth::preset_token`]), as [`TokenOutcome`].
fn preset_outcome(
    rt: &Handle,
    cfg: &kludge_oauth::PresetConfig,
    kv: Arc<dyn KvStore>,
) -> Result<TokenOutcome, String> {
    let (token, out) = rt
        .block_on(oauth::preset_token(cfg, kv, false))
        .map_err(|e| format!("preset {}: {e}", cfg.name()))?;
    Ok(TokenOutcome {
        token,
        source: if out.fetched {
            TokenSource::Fetched
        } else {
            TokenSource::Cache
        },
        expires_at: out.expires_at,
        preset: Some(out.name),
    })
}

/// The bearer token `job`'s auth produces (see [`token_headless`]).
fn token_of_job(rt: &Handle, job: &crate::SendJob) -> Result<TokenOutcome, String> {
    if let Some(p) = &job.preset {
        let cfg = p.clone()?;
        return preset_outcome(rt, &cfg, job.kv.clone());
    }
    let auth = &job.state.auth;
    match auth.kind {
        AuthKind::OAuth2 => {
            let (res, cached) = rt.block_on(oauth::fresh_manual(
                &auth.oauth,
                &job.env_vars,
                job.kv.clone(),
            ));
            match res? {
                Some(r) => Ok(TokenOutcome {
                    token: r.access_token,
                    source: if cached {
                        TokenSource::Cache
                    } else {
                        TokenSource::Fetched
                    },
                    expires_at: r.expires_at,
                    preset: None,
                }),
                None => {
                    // The request's own, only when it is this profile's.
                    let own = oauth::own_tokens(&auth.oauth, &job.env_vars);
                    let token = apply_vars(&own.access_token, &job.env_vars);
                    if token.is_empty() {
                        return Err("OAuth 2.0 without a token or a token URL".into());
                    }
                    Ok(TokenOutcome {
                        token,
                        source: TokenSource::Request,
                        expires_at: own.expires_at,
                        preset: None,
                    })
                }
            }
        }
        AuthKind::Bearer => {
            let token = apply_vars(&auth.bearer_token, &job.env_vars);
            if token.is_empty() {
                return Err("the Bearer token is empty".into());
            }
            Ok(TokenOutcome {
                token,
                source: TokenSource::Request,
                expires_at: 0,
                preset: None,
            })
        }
        other => Err(format!(
            "auth `{}` gives no bearer token (OAuth 2.0, Bearer or a token preset do)",
            format!("{other:?}").to_lowercase()
        )),
    }
}

/// A language `kludge http code --lang` writes (the tab's `yC` targets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeLang {
    /// JavaScript `fetch`.
    Js,
    /// Python `requests`.
    Py,
    Httpie,
    /// Go `net/http`.
    Go,
    /// Rust `reqwest` (blocking).
    Rust,
}

impl CodeLang {
    /// The `--lang` words, in help order.
    pub const NAMES: [&'static str; 5] = ["py", "js", "go", "rust", "httpie"];

    /// `--lang <word>` (any case; `python`, `javascript`, `fetch` too).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "js" | "javascript" | "fetch" => Self::Js,
            "py" | "python" => Self::Py,
            "httpie" | "http" => Self::Httpie,
            "go" => Self::Go,
            "rust" | "rs" => Self::Rust,
            _ => return None,
        })
    }

    /// Its index in `codegen::TARGETS`.
    fn target(self) -> usize {
        match self {
            Self::Js => 0,
            Self::Py => 1,
            Self::Httpie => 2,
            Self::Go => 3,
            Self::Rust => 4,
        }
    }
}

/// What [`export_headless`] writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// The tab's `yc`: a `curl` command.
    Curl,
    /// The tab's `yC`: code in a language.
    Code(CodeLang),
    /// A hurl file (`export/hurl.rs`): `{{KEY}}` kept, auth over
    /// variables; the path may be a collection or a folder too.
    Hurl,
}

/// An export: the text, and what had no form in it (one stderr line
/// each; only hurl has any).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exported {
    pub text: String,
    pub warnings: Vec<String>,
}

/// Request `path` in `format`: curl and code exactly as the tab's `yc` /
/// `yC` copy it (`{{KEY}}` resolved - a command to run; a preset's token
/// left out); hurl with `{{KEY}}` kept, for a request, a folder or a
/// collection (every request in tree order).
pub fn export_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    path: &str,
    format: ExportFormat,
) -> Result<Exported, String> {
    let mut tab = open_tab(kv, rt, req)?;
    if format == ExportFormat::Hurl {
        let (hurl, _) = tab.hurl_plan(path)?;
        return Ok(Exported {
            text: hurl.text,
            warnings: hurl.warnings,
        });
    }
    tab.load_path(path)?;
    let job = tab.live_job();
    let text = match format {
        ExportFormat::Curl => {
            crate::curl::to_curl(&job.state, &job.env_vars, &job.cookies, &job.conn)
        }
        ExportFormat::Code(lang) => codegen::render(
            lang.target(),
            &codegen::resolve(&job.state, &job.env_vars, &job.cookies),
        ),
        ExportFormat::Hurl => unreachable!("written above"),
    };
    Ok(Exported {
        text,
        warnings: Vec::new(),
    })
}

impl HttpTab {
    /// The requests `target` names - a request, a folder (its requests and
    /// subfolders' in tree order) or a collection - as a hurl file, with
    /// each request's send job (`job_for`, as the runner builds them).
    pub(crate) fn hurl_plan(
        &self,
        target: &str,
    ) -> Result<(crate::export::hurl::Hurl, Vec<crate::SendJob>), String> {
        let picks: Vec<(usize, usize)> = match self.request_of_path(target) {
            Ok(one) => vec![one],
            Err(not_a_request) => match self.resolve_run_target(target) {
                Ok(crate::tree::TreeTarget::Collection(c)) => {
                    crate::runner::requests_in_order(&self.collections[c], "")
                        .into_iter()
                        .map(|i| (c, i))
                        .collect()
                }
                Ok(crate::tree::TreeTarget::Folder(c, f)) => {
                    crate::runner::requests_in_order(&self.collections[c], &f)
                        .into_iter()
                        .map(|i| (c, i))
                        .collect()
                }
                Ok(crate::tree::TreeTarget::Request(c, r)) => vec![(c, r)],
                Err(_) => return Err(not_a_request),
            },
        };
        if picks.is_empty() {
            return Err(format!("no requests in `{}`", target.trim()));
        }
        Ok(self.hurl_of(target.trim().trim_matches('/'), &picks))
    }

    /// The requests `picks` (`(collection, request)` indexes) as one hurl
    /// file headed `title`, with each one's send job (`job_for`).
    pub(crate) fn hurl_of(
        &self,
        title: &str,
        picks: &[(usize, usize)],
    ) -> (crate::export::hurl::Hurl, Vec<crate::SendJob>) {
        let mut entries = Vec::with_capacity(picks.len());
        for &(c, i) in picks {
            let col = &self.collections[c];
            let r = &col.requests[i];
            let path = format!("{}/{}", col.name, request_rel(r));
            entries.push((path, self.job_for(Some(c), r)));
        }
        let hurl = crate::export::hurl::write(title, &entries);
        (hurl, entries.into_iter().map(|(_, j)| j).collect())
    }

    /// The live request (`live_job`: the working copy, an unsaved edit
    /// included) as hurl, headed by its tree path (`request` when unsaved).
    pub(crate) fn live_hurl(&self) -> crate::export::hurl::Hurl {
        let saved = match self.current {
            Some(crate::SidebarRef::Request { col, req }) => {
                self.collections.get(col).and_then(|c| {
                    c.requests
                        .get(req)
                        .map(|r| format!("{}/{}", c.name, request_rel(r)))
                })
            }
            _ => None,
        };
        let path = saved.unwrap_or_else(|| "request".to_string());
        crate::export::hurl::write(&path, &[(path.clone(), self.live_job())])
    }
}

/// A finished `kludge http hurl --run`.
#[derive(Clone, Debug, Serialize)]
pub struct HurlRun {
    /// The `.hurl` file hurl ran (removed afterwards unless `-o` named it).
    pub file: PathBuf,
    pub kept: bool,
    /// hurl's exit code (`-1`: killed by a signal).
    pub exit_code: i32,
    /// The variables handed over in the variables file (names only).
    pub variables: Vec<String>,
    /// What had no hurl form, and variables the profile does not set.
    pub warnings: Vec<String>,
}

/// What `kludge http hurl --run` says when there is no `hurl`.
pub const HURL_MISSING: &str = "hurl not on PATH (brew install hurl)";

/// Export `target` as hurl (to `out`, kept, or a temp file) and run `hurl
/// --test` on it: the variables it reads - the profile's `{{KEY}}`s, a
/// fresh token per token variable (`token_headless`'s path: the shared
/// cache while good), the literal credentials - go to a variables file of
/// mode 0600 in a private temp directory, never argv, and that directory
/// is removed when hurl ends. hurl gets the profile's `[env]` part
/// (`apply_env`), `--file-root` = `req.cwd` (multipart files resolve as
/// in the tab), then `hurl_args`; its report goes to this process's
/// stderr. `Err`: nothing ran (a bad target, a token that could not be
/// fetched, [`HURL_MISSING`]).
pub fn hurl_run_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    target: &str,
    out: Option<&std::path::Path>,
    hurl_args: &[String],
) -> Result<HurlRun, String> {
    use crate::export::hurl::Fill;
    let tab = open_tab(kv, rt.clone(), req)?;
    let (hurl, jobs) = tab.hurl_plan(target)?;
    let mut warnings = hurl.warnings.clone();
    let mut values: Vec<(String, String)> = Vec::new();
    for v in &hurl.vars {
        let job = &jobs[v.entry];
        let value = match &v.fill {
            Fill::Var => {
                let t = format!("{{{{{}}}}}", v.name);
                let got = apply_vars(&t, &job.env_vars);
                if got == t {
                    warnings.push(format!(
                        "variable {}: profile {} does not set it",
                        v.name,
                        tab.active_env_name()
                    ));
                    continue;
                }
                got
            }
            Fill::Token => {
                token_of_job(&rt, job)
                    .map_err(|e| format!("{}: {e}", v.name))?
                    .token
            }
            Fill::Secret(raw) => apply_vars(raw, &job.env_vars),
        };
        values.push((v.name.clone(), value));
    }
    let vars_text = crate::export::hurl::variables_file(&values)?;
    let dir = PrivateDir::new()?;
    let vars_path = dir.0.join("variables");
    write_private(&vars_path, &vars_text)?;
    let (file, kept) = match out {
        Some(p) => (p.to_path_buf(), true),
        None => (dir.0.join("run.hurl"), false),
    };
    std::fs::write(&file, &hurl.text).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut cmd = std::process::Command::new("hurl");
    cmd.arg("--test")
        .arg("--variables-file")
        .arg(&vars_path)
        .arg("--file-root")
        .arg(&req.cwd)
        .args(hurl_args)
        .arg(&file)
        .current_dir(&req.cwd)
        .stdin(std::process::Stdio::null());
    tab.ctx.apply_child_env(&mut cmd);
    let status = cmd.status().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => HURL_MISSING.to_string(),
        _ => format!("hurl: {e}"),
    })?;
    drop(dir);
    Ok(HurlRun {
        file,
        kept,
        exit_code: status.code().unwrap_or(-1),
        variables: values.into_iter().map(|(k, _)| k).collect(),
        warnings,
    })
}

/// A temp directory only this user can enter, removed on drop.
struct PrivateDir(PathBuf);

impl PrivateDir {
    fn new() -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kludge-hurl-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Write `text` to a new file of mode 0600.
fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// One `kludge http history` row.
#[derive(Clone, Debug, Serialize)]
pub struct HistoryRow {
    /// The entry's key (microseconds): `history show <id>`.
    pub id: i64,
    /// `YYYY-MM-DD HH:MM:SS` UTC.
    pub time: String,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub elapsed_ms: u128,
    pub size_bytes: usize,
    /// `collection/name` of the saved request sent.
    pub request: Option<String>,
    pub profile: Option<String>,
    /// Where a full-text match was found (the body, say).
    pub snippet: Option<String>,
    /// Something in it was masked (in `history show`: anywhere in the
    /// entry); `false` with `--reveal`.
    pub masked: bool,
}

fn history_row(e: &HistoryEntry, snippet: Option<String>) -> HistoryRow {
    HistoryRow {
        id: e.ts,
        time: crate::cookies::date_time(e.ts / 1_000_000),
        method: e.method.clone(),
        url: e.url.clone(),
        status: e.status,
        elapsed_ms: e.elapsed_ms,
        size_bytes: e.size_bytes,
        request: e.request_name.clone(),
        profile: e.env_name.clone(),
        snippet,
        masked: false,
    }
}

/// `row` with its secrets masked, as `history show` masks the entry: the
/// URL's secret query values and, in the snippet, every string `history
/// show` hides in the body (`body_secrets`) and `mask_text`'s rule.
fn mask_row(row: &mut HistoryRow, body_secrets: &[String]) {
    let (url, mut masked) = masked_url(&row.url);
    row.url = url;
    if let Some(s) = &mut row.snippet {
        let mut t = s.clone();
        for v in body_secrets {
            if t.contains(v.as_str()) {
                t = t.replace(v.as_str(), SHOW_MASK);
                masked = true;
            }
        }
        let (t, m) = kludge_storage::mask_text(&t);
        masked |= m;
        *s = t;
    }
    row.masked = masked;
}

/// The newest `n` sends, newest first; with a `query`, those it matches
/// as the history overlay's `/` does (every word in the line, or the
/// store's full-text index - response bodies included). Secrets masked
/// unless `reveal` (`mask_row`: the URL's query, the snippet).
pub fn history_headless(kv: &dyn KvStore, n: usize, query: &str, reveal: bool) -> Vec<HistoryRow> {
    let entries = history::load(kv);
    let row = |e: &HistoryEntry, snippet: Option<String>| {
        let mut r = history_row(e, snippet);
        if !reveal {
            let secrets = match r.snippet {
                Some(_) => json_secrets(&history::body_of(kv, e.ts)).map_or_else(Vec::new, |s| s.0),
                None => Vec::new(),
            };
            mask_row(&mut r, &secrets);
        }
        r
    };
    if query.trim().is_empty() {
        return entries.iter().take(n).map(|e| row(e, None)).collect();
    }
    let hay: Vec<String> = entries.iter().map(history::hay_of).collect();
    let (shown, snippets) = history::matching(kv, &hay, &entries, query, None);
    shown
        .into_iter()
        .take(n)
        .map(|i| {
            let e = &entries[i];
            row(e, snippets.get(&e.ts).cloned())
        })
        .collect()
}

/// One history entry in full (`kludge http history show <id>`).
#[derive(Clone, Debug, Serialize)]
pub struct HistoryDetail {
    #[serde(flatten)]
    pub row: HistoryRow,
    pub status_text: String,
    /// The request as it was sent from the tab (`{{KEY}}` kept): its
    /// enabled headers and its body.
    pub request_headers: Vec<(String, String)>,
    pub request_body: String,
    pub response_headers: Vec<(String, String)>,
    /// The kept body (cut at `[http] history_body_kb`).
    pub body: String,
    pub body_cut: bool,
}

/// History entry `id` (its key), or `None`; secrets masked unless
/// `reveal`, as `show` masks a request: the URL's secret query values,
/// every secret request and response header (`masked_header`), and both
/// bodies (`masked_body`). `row.masked` says whether anything was.
pub fn history_entry_headless(kv: &dyn KvStore, id: i64, reveal: bool) -> Option<HistoryDetail> {
    let mut d = history_entry_raw(kv, id)?;
    if reveal {
        return Some(d);
    }
    let (url, mut masked) = masked_url(&d.row.url);
    d.row.url = url;
    for (k, v) in d
        .request_headers
        .iter_mut()
        .chain(d.response_headers.iter_mut())
    {
        if let Some(m) = masked_header(k, v) {
            *v = m;
            masked = true;
        }
    }
    for b in [&mut d.request_body, &mut d.body] {
        let (t, m) = masked_body(b);
        *b = t;
        masked |= m;
    }
    d.row.masked = masked;
    Some(d)
}

/// History entry `id` as stored.
fn history_entry_raw(kv: &dyn KvStore, id: i64) -> Option<HistoryDetail> {
    let bytes = kv.get(crate::TREE_HISTORY, &id.to_be_bytes()).ok()??;
    let e: HistoryEntry = serde_json::from_slice(&bytes).ok()?;
    let resp = e.response.clone().unwrap_or_default();
    let (request_headers, request_body) = e
        .request
        .as_ref()
        .map(|r| {
            (
                r.headers
                    .iter()
                    .filter(|h| h.enabled && !h.key.is_empty())
                    .map(|h| (h.key.clone(), h.value.clone()))
                    .collect(),
                r.body.clone(),
            )
        })
        .unwrap_or_default();
    Some(HistoryDetail {
        row: history_row(&e, None),
        status_text: resp.status_text,
        request_headers,
        request_body,
        response_headers: resp.headers,
        body: history::body_of(kv, id),
        body_cut: resp.body_cut,
    })
}

/// One `kludge http providers` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderRow {
    pub name: String,
    /// It has a saved entry (`http/providers`; the row's `[x]`).
    pub saved: bool,
}

/// The saved provider entries' names (`http/providers`), sorted - a store
/// read only, never Valkey (shell completion offers them).
pub fn saved_provider_names(kv: &dyn KvStore) -> Vec<String> {
    crate::providers::load_entries(kv).into_keys().collect()
}

/// The provider names the tab's providers row lists (`SCAN <prefix>*` on
/// `[http.providers] valkey`, the text after the prefix up to `:` / `/`),
/// narrowed to those holding `filter` (any case).
pub fn providers_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    filter: &str,
) -> Result<Vec<ProviderRow>, String> {
    let mut tab = open_tab(kv, rt, req)?;
    let needle = filter.to_lowercase();
    Ok(tab
        .provider_names_blocking()?
        .into_iter()
        .filter(|(n, _)| needle.is_empty() || n.to_lowercase().contains(&needle))
        .map(|(name, saved)| ProviderRow { name, saved })
        .collect())
}

/// The body the tab would fill for provider `name`.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderBody {
    pub name: String,
    /// `saved` (its entry), `schema` (a JSON Schema's sample), `sample` (a
    /// sample body, strings blanked), `text` (not JSON) or `empty`.
    pub source: String,
    pub body: String,
}

/// Provider `name`'s body: its saved entry's, else built from its Valkey
/// schema (`body_from_schema`). A saved entry needs no Valkey.
pub fn provider_body_headless(
    kv: Arc<dyn KvStore>,
    rt: Handle,
    req: &HeadlessReq,
    name: &str,
) -> Result<ProviderBody, String> {
    let mut tab = open_tab(kv, rt, req)?;
    let (body, _, source) = tab.provider_body_blocking(name)?;
    Ok(ProviderBody {
        name: name.to_string(),
        source: source.to_string(),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MemKv, net_rt, respond, serve};
    use kludge_storage::{EnvStore, Section};

    /// A store with profile `dev` and collection `api`: `users/list`,
    /// `users/get`, `admin/purge` and `ping` at the root.
    fn store(base: &str) -> Arc<dyn KvStore> {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let envs = EnvStore::new(kv.clone());
        envs.seed_defaults().unwrap();
        let mut dev = envs.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "BASE", base);
        dev.set(Section::Http, "API_KEY", "k-very-secret-1");
        envs.save(&dev).unwrap();
        let mut c = crate::Collection {
            name: "api".into(),
            folders: vec!["users".into(), "admin".into()],
            ..crate::Collection::default()
        };
        for (folder, name, method, path) in [
            ("", "ping", "GET", "/ping"),
            ("users", "list", "GET", "/users?api_key={{API_KEY}}"),
            ("users", "get", "GET", "/users/1"),
            ("admin", "purge", "DELETE", "/purge"),
        ] {
            let mut r = crate::import::blank_request(name, method);
            r.folder = folder.into();
            r.url = format!("{{{{BASE}}}}{path}");
            if name == "get" {
                r.headers
                    .push(crate::curl::header("X-Api-Key", "{{API_KEY}}"));
            }
            c.requests.push(r);
        }
        crate::import::save_row(&*kv, &c).unwrap();
        kv
    }

    fn req() -> HeadlessReq {
        HeadlessReq {
            profile: "DEV".into(),
            cwd: std::env::temp_dir(),
            ..HeadlessReq::default()
        }
    }

    #[test]
    fn ls_is_tree_order_and_paths_resolve() {
        let rt = net_rt();
        let kv = store("http://127.0.0.1:9");
        let rows = list_headless(kv.clone(), rt.handle().clone(), "").unwrap();
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "api/users/list",
                "api/users/get",
                "api/admin/purge",
                "api/ping"
            ]
        );
        let rows = list_headless(kv.clone(), rt.handle().clone(), "API/admin").unwrap();
        assert_eq!(rows[0].method, "DELETE");
        assert!(list_headless(kv.clone(), rt.handle().clone(), "api/nope").is_err());
        let tab = open_tab(kv, rt.handle().clone(), &req()).unwrap();
        // Stored order: ping, list, get, purge.
        assert_eq!(tab.request_of_path("api/users/get").unwrap(), (0, 2));
        assert_eq!(tab.request_of_path("/Api/USERS/GET/").unwrap(), (0, 2));
        let e = tab.request_of_path("api/users/nope").unwrap_err();
        assert!(e.contains("there are: ping, users/list"), "{e}");
        assert!(tab.request_of_path("api").is_err());
    }

    #[test]
    fn show_resolves_and_masks_unless_revealed() {
        let rt = net_rt();
        let kv = store("http://h.test");
        let s = show_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api/users/get",
            false,
        )
        .unwrap();
        assert_eq!(s.url, "http://h.test/users/1");
        assert!(s.headers.contains(&("X-Api-Key".into(), "********".into())));
        let s = show_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api/users/list",
            false,
        )
        .unwrap();
        assert_eq!(s.url, "http://h.test/users?api_key=********");
        let s = show_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api/users/list",
            true,
        )
        .unwrap();
        assert_eq!(s.url, "http://h.test/users?api_key=k-very-secret-1");
        // `--var` wins over the profile, in memory only.
        let mut r = req();
        r.vars.push(("BASE".into(), "http://other.test".into()));
        let s = show_headless(kv.clone(), rt.handle().clone(), &r, "api/ping", false).unwrap();
        assert_eq!(s.url, "http://other.test/ping");
        let dev = EnvStore::new(kv).load("dev").unwrap().unwrap();
        assert_eq!(dev.lookup("BASE").unwrap().value, "http://h.test");
    }

    #[test]
    fn send_records_history_and_curl_matches_yc() {
        let rt = net_rt();
        let base = serve(|_req, s| respond(s, 200, "application/json", r#"{"word":"zebra"}"#));
        let kv = store(&base);
        let out = send_headless(kv.clone(), rt.handle().clone(), &req(), "api/ping", None).unwrap();
        assert_eq!(out.status, 200);
        assert_eq!(out.body, r#"{"word":"zebra"}"#);
        assert!(out.pretty.unwrap().contains("\n"));
        let h = history_headless(&*kv, 10, "", false);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].request.as_deref(), Some("api/ping"));
        assert_eq!(Some(h[0].id), out.history_id);
        assert!(!h[0].masked);
        let d = history_entry_headless(&*kv, h[0].id, false).unwrap();
        assert_eq!(d.body, r#"{"word":"zebra"}"#);
        assert!(!d.row.masked, "nothing secret: nothing masked");
        let curl = export_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api/ping",
            ExportFormat::Curl,
        )
        .unwrap()
        .text;
        assert!(curl.contains(&format!("{base}/ping")), "{curl}");
        let py = export_headless(
            kv,
            rt.handle().clone(),
            &req(),
            "api/ping",
            ExportFormat::Code(CodeLang::parse("py").unwrap()),
        )
        .unwrap()
        .text;
        assert!(py.contains("import requests"), "{py}");
    }

    #[test]
    fn providers_without_a_reader_need_the_cloud_addon() {
        let rt = net_rt();
        let kv = store("http://127.0.0.1:9");
        let mut r = req();
        r.providers = Some(ProvidersConfig {
            valkey: "redis://x".into(),
            prefix: "adaptv2:dev:".into(),
            ..ProvidersConfig::default()
        });
        let e = providers_headless(kv.clone(), rt.handle().clone(), &r, "").unwrap_err();
        assert_eq!(e, "providers (needs the Cloud addon)");
        let e = provider_body_headless(kv, rt.handle().clone(), &r, "x").unwrap_err();
        assert!(e.ends_with("(needs the Cloud addon)"), "{e}");
    }

    /// `kludge http presets`' host column: the host alone, never the
    /// scheme, user info, port, path or query; nothing for an unresolved
    /// `{{KEY}}`.
    #[test]
    fn the_token_host_is_the_host_alone() {
        for (url, host) in [
            ("https://auth.example.com/oauth2/token", "auth.example.com"),
            (
                "https://u:pw@auth.example.com:8443/t?x=1",
                "auth.example.com",
            ),
            ("http://127.0.0.1:9/token", "127.0.0.1"),
            ("https://[::1]:443/t", "::1"),
            ("auth.example.com", "auth.example.com"),
            ("https://{{HOST}}/token", ""),
        ] {
            assert_eq!(url_host(url), host, "{url}");
        }
    }

    /// `history show`'s masking: a JSON body's secret strings replaced
    /// where they stand (layout, key order and a key named like the
    /// secret kept; numbers under a secret-looking key untouched), a text
    /// body by `mask_text`; headers by the DB view's rule, the scheme of
    /// an `Authorization` kept; an empty value hides nothing.
    #[test]
    fn history_masking_keeps_the_body_layout_and_the_scheme() {
        let body = "{\n  \"user\": \"me\",\n  \"session_token\": \"st-zzz\",\n  \"st-zzz\": 1,\n  \"usage\": {\"total_tokens\": 12},\n  \"keys\": [{\"key\": \"X-Api-Key\", \"value\": \"hk-1\"}]\n}";
        let (out, masked) = masked_body(body);
        assert!(masked);
        assert_eq!(
            out,
            "{\n  \"user\": \"me\",\n  \"session_token\": \"********\",\n  \"st-zzz\": 1,\n  \"usage\": {\"total_tokens\": 12},\n  \"keys\": [{\"key\": \"X-Api-Key\", \"value\": \"********\"}]\n}"
        );
        assert_eq!(
            masked_body(r#"{"b":1,"a":"x"}"#),
            (r#"{"b":1,"a":"x"}"#.into(), false)
        );
        let (out, masked) = masked_body("grant_type=password&password=pw-1&user=me");
        assert!(masked);
        assert_eq!(out, "grant_type=password&password=********&user=me");
        assert_eq!(masked_body(""), (String::new(), false));
        // A secret written with an escape serde would not use: re-printed.
        let escaped = format!("{{\"token\":\"a{}0062c\"}}", "\\u");
        let (out, masked) = masked_body(&escaped);
        assert!(masked);
        assert!(!out.contains("abc") && !out.contains("\\u0062"), "{out}");
        assert!(out.contains("\"token\": \"********\""), "{out}");

        assert_eq!(
            masked_header("Authorization", "Bearer abc123").as_deref(),
            Some("Bearer ********")
        );
        assert_eq!(
            masked_header("authorization", "abc123").as_deref(),
            Some("********")
        );
        assert_eq!(
            masked_header("Set-Cookie", "sid=1; Path=/").as_deref(),
            Some("********")
        );
        assert_eq!(
            masked_header("Cookie", "sid=1").as_deref(),
            Some("********")
        );
        assert_eq!(masked_header("X-Api-Key", "k").as_deref(), Some("********"));
        assert_eq!(masked_header("Accept", "application/json"), None);
        assert_eq!(masked_header("Authorization", ""), None);
        assert_eq!(
            masked_url("https://h/x?api_key=xyz&page=2&token="),
            ("https://h/x?api_key=********&page=2&token=".into(), true)
        );
        assert_eq!(
            masked_url("https://h/x?page=2"),
            ("https://h/x?page=2".into(), false)
        );
    }
}
