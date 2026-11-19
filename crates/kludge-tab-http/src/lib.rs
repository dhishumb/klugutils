use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
    time::Instant,
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs, Wrap},
};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use kludge_storage::{EnvProfile, EnvStore, EnvVar, KvStore, MASK, SHARED_PROFILE};
use kludge_tab_api::{
    Attachment, ChatContext, Clip, HelpSection, ProfileGrid, SessionCtx, Tab, TabAction,
};

/// A `SavedRequest` from a request tab's fields: the live ones (`self`)
/// or a parked slot's - both have the same field names.
macro_rules! request_of {
    ($s:expr) => {
        $crate::SavedRequest {
            method: $crate::METHODS[$s.method_idx.min($crate::METHODS.len() - 1)].to_string(),
            url: $s.url.clone(),
            headers: $s.headers.clone(),
            params: $s.params.clone(),
            body: $s.body.clone(),
            body_kind: $s.body_kind,
            body_content_type: $s.body_content_type.clone(),
            body_form: $s.body_form.clone(),
            body_multipart: $s.body_multipart.clone(),
            body_variables: $s.body_variables.clone(),
            auth: $s.auth.clone(),
            timeout_ms: $s.timeout_ms,
            follow_redirects: $s.follow_redirects,
            max_redirects: $s.max_redirects,
            pre_script: $s.pre_script.clone(),
            post_script: $s.post_script.clone(),
            pre_lang: $s.pre_lang,
            post_lang: $s.post_lang,
            asserts: $s.asserts.clone(),
            tests: $s.tests.clone(),
            notes: $s.notes.clone(),
            vars_pre: $s.vars_pre.clone(),
            vars_post: $s.vars_post.clone(),
            ..$crate::SavedRequest::default()
        }
    };
}

/// Copy a `SavedRequest`'s fields into a request tab's (the inverse of
/// `request_of!`).
macro_rules! fill_from_request {
    ($d:expr, $r:expr) => {{
        let r = $r;
        $d.method_idx = $crate::METHODS
            .iter()
            .position(|m| m.eq_ignore_ascii_case(&r.method))
            .unwrap_or(0);
        $d.url = r.url.clone();
        $d.headers = r.headers.clone();
        $d.params = r.params.clone();
        $d.body = r.body.clone();
        $d.body_kind = r.body_kind;
        $d.body_content_type = r.body_content_type.clone();
        $d.body_form = r.body_form.clone();
        $d.body_multipart = r.body_multipart.clone();
        $d.body_variables = r.body_variables.clone();
        $d.auth = r.auth.clone();
        $d.timeout_ms = r.timeout_ms;
        $d.follow_redirects = r.follow_redirects;
        $d.max_redirects = r.max_redirects;
        // Backward-compat: requests saved before body kinds had a single
        // text body. Treat any non-empty body with kind unset as Raw so
        // the user sees / edits what was saved.
        if r.body_kind == $crate::BodyKind::None && !r.body.is_empty() {
            $d.body_kind = $crate::BodyKind::Raw;
        }
        $d.pre_script = r.pre_script.clone();
        $d.post_script = r.post_script.clone();
        $d.pre_lang = r.pre_lang;
        $d.post_lang = r.post_lang;
        $d.asserts = r.asserts.clone();
        $d.tests = r.tests.clone();
        $d.notes = r.notes.clone();
        $d.vars_pre = r.vars_pre.clone();
        $d.vars_post = r.vars_post.clone();
    }};
}

mod asserts;
mod auth;
mod body_edit;
mod codegen;
mod coll_vars;
mod conn;
mod cookies;
mod curl;
mod curl_import_form;
#[cfg(test)]
mod curl_import_tests;
mod dynvars;
pub mod entries;
mod entries_picker;
#[cfg(test)]
mod entries_tests;
pub mod export;
#[cfg(test)]
mod extras_tests;
#[cfg(test)]
mod scripting_tests;
mod headless;
pub mod import;
mod history;
mod inherit;
mod json;
mod oauth;
mod open_target;
#[cfg(test)]
mod pass2_tests;
#[cfg(test)]
mod preset_tests;
#[cfg(test)]
mod user_token_tests;
mod popup;
mod profiles;
mod providers;
pub mod request_edit;
mod resp_tools;
mod response;
mod runner;
mod scripts;
mod stream;
mod tabs;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod spec_url_tests;
mod tree;
pub use headless::{
    CheckRow, CodeLang, ExportFormat, Exported, HURL_MISSING, HeadlessReq, HistoryDetail,
    HistoryRow, HurlRun, PresetInfo, ProviderBody, ProviderRow, RequestRow, SendError, SendOutcome,
    ShownRequest, TokenOutcome, TokenSource, UrlAuth, export_headless, fetch_definition_headless,
    history_entry_headless, history_headless, hurl_run_headless, list_headless, presets_headless,
    provider_body_headless, providers_headless, saved_provider_names, send_edited_headless,
    send_headless, show_headless, token_headless, token_preset_headless,
};
pub use headless::entries_headless;
pub use providers::{ProviderSaved, providers_generation, store_provider_entry};
pub use request_edit::{AuthOverride, EditableAuth, EditableHeader, EditableRequest, RequestEdit};
pub use oauth::{Pruned, prune_expired};
pub use runner::{HeadlessOutcome, HeadlessRun, run_headless};
use profiles::{ProfFocus, ProfIo, SideView};
use tree::{TreeState, TreeTarget};

const REQUEST_TABS: &[&str] = &[
    "Params", "Headers", "Body", "Auth", "Settings", "Scripts", "Assert", "Vars", "Docs",
];
const RESPONSE_TABS: &[&str] = &["Body", "Headers", "Cookies", "Logs"];
/// The `g` prefix's second keys (the which-key sheet).
const G_CHORDS: &[(&str, &str)] = &[
    ("g t", "next request tab"),
    ("g T", "previous request tab"),
    ("g g", "top (the pane's g)"),
    ("g r", "the runner's results"),
];
/// The `y` chord's second keys (the which-key sheet; not in the
/// Collections tree, where `y` yanks the request, nor the response body).
const Y_CHORDS: &[(&str, &str)] = &[
    ("y y", "the full URL"),
    ("y h", "the host"),
    ("y p", "the path"),
    ("y q", "the query"),
    ("y c", "the request as curl"),
    ("y C", "the request as code (a picker)"),
];
/// The Collections tree's `z` chord (vim's fold vocabulary).
const Z_CHORDS: &[(&str, &str)] = &[
    ("z R", "open every folder"),
    ("z M", "close every folder"),
    ("z a", "fold this row"),
];
/// The request pane's Here title, and its `S` row.
const REQUEST_PANE_HERE: &str = "Here: request pane";
const REQUEST_SAVE_HERE: (&str, &str) = (
    "S",
    "save the request (other windows follow a saved request; unsaved edits stay in this window)",
);
/// The status line of a send from a tab with unsaved edits.
const UNSAVED_SENT: &str = "sent unsaved edits - S saves them for every window";
/// The request pane's border title while the active tab is dirty.
const UNSAVED_TITLE: &str = " unsaved - S saves ";
/// ... and the stored request changed underneath (`elsewhere`).
const ELSEWHERE_TITLE: &str = " saved in another window since your edit - S overwrites it ";
const METHODS: &[&str] =
    &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "WS"];

const TREE_COLLECTIONS: &str = "http/collections";
const TREE_HISTORY: &str = kludge_storage::HTTP_HISTORY_TABLE;
const HISTORY_LIMIT: usize = 1024;

/// Response bodies are kept up to this size (the view is windowed, so a
/// big one costs memory, not frame time).
const RESPONSE_BODY_LIMIT: usize = 16 * 1024 * 1024;

// ───────────────────────────────────────────────────────────────────
// Slot-sync field list (Phase 6b lite).
//
// `HttpTab`'s 35 "live" per-request fields are shadow copies of
// whatever request slot is currently active. Switching slots calls
// `save_active_into_slot` to push the live fields back into the
// slot, then `load_from_slot` to pull the new slot's contents up.
// Pre-12/6b those two methods were hand-written mirrors — adding a
// new field meant editing both, and forgetting one caused silent
// data loss on slot switch (the field's value from the inactive
// slot would just stay visible).
//
// The macros below generate both methods from a single field list.
// Each entry tags how to move the value:
//
//   `copy` — primitive / `Copy` type, plain assignment.
//   `take` — owned data (`String`, `Vec`, structs with `Default`);
//            uses `std::mem::take` so the source ends up at its
//            default (matching the pre-12/6b semantics).
//   `opt`  — `Option<T>`; uses `Option::take` so the source ends
//            up as `None`.
//
// Adding a new per-slot field is one line in `with_http_slot_fields!`;
// drift between save and load is structurally impossible.
macro_rules! with_http_slot_fields {
    ($cb:ident ! { $($prefix:tt)* }) => {
        $cb! {
            $($prefix)*
            ; method_idx: copy
            ; url: take
            ; headers: take
            ; params: take
            ; body: take
            ; pre_script: take
            ; post_script: take
            ; pre_lang: copy
            ; post_lang: copy
            ; asserts: take
            ; tests: take
            ; notes: take
            ; vars_pre: take
            ; vars_post: take
            ; current: opt
            ; dirty: copy
            ; elsewhere: copy
            ; edit_target: opt
            ; edit_cursor: copy
            ; request_tab: copy
            ; response_tab: copy
            ; headers_cursor: copy
            ; params_cursor: copy
            ; form_cursor: copy
            ; auth_cursor: copy
            ; settings_cursor: copy
            ; body_kind: copy
            ; body_content_type: take
            ; body_variables: take
            ; body_form: take
            ; body_multipart: take
            ; multipart_cursor: copy
            ; auth: take
            ; timeout_ms: copy
            ; follow_redirects: copy
            ; max_redirects: copy
            ; url_field: copy
            ; script_field: copy
            ; response: take
            ; resp_view: take
            ; script_logs: take
            ; send_rx: opt
            ; send_abort: opt
            ; oauth_rx: opt
        }
    };
}

macro_rules! slot_sync_save_body {
    {
        $self_:ident , $slot:ident
        $(; $name:ident : $kind:tt)*
    } => {
        $( slot_sync_save_body!(@one $self_, $slot, $name, $kind); )*
    };
    (@one $self_:ident, $slot:ident, $name:ident, copy) => {
        $slot.$name = $self_.$name;
    };
    (@one $self_:ident, $slot:ident, $name:ident, take) => {
        $slot.$name = std::mem::take(&mut $self_.$name);
    };
    (@one $self_:ident, $slot:ident, $name:ident, opt) => {
        $slot.$name = $self_.$name.take();
    };
}

macro_rules! slot_sync_load_body {
    {
        $self_:ident , $slot:ident
        $(; $name:ident : $kind:tt)*
    } => {
        $( slot_sync_load_body!(@one $self_, $slot, $name, $kind); )*
    };
    (@one $self_:ident, $slot:ident, $name:ident, copy) => {
        $self_.$name = $slot.$name;
    };
    (@one $self_:ident, $slot:ident, $name:ident, take) => {
        $self_.$name = std::mem::take(&mut $slot.$name);
    };
    (@one $self_:ident, $slot:ident, $name:ident, opt) => {
        $self_.$name = $slot.$name.take();
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    Sidebar,
    Url,
    Request,
    Response,
}

/// Which slice of the current URL to drop on the clipboard. Set by
/// the `Y` / `yh` / `yp` / `yq` / `yy` chords.
#[derive(Clone, Copy)]
enum UrlPart {
    /// The whole URL as the user typed it (with env-var refs unresolved).
    Full,
    /// Host + port (e.g. `api.example.com:8080`).
    Host,
    /// Path including the leading `/` (empty if absent).
    Path,
    /// Query string without the leading `?`.
    Query,
}

impl UrlPart {
    fn label(self) -> &'static str {
        match self {
            UrlPart::Full => "url",
            UrlPart::Host => "host",
            UrlPart::Path => "path",
            UrlPart::Query => "query",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UrlField {
    Method,
    Url,
}

impl Default for UrlField {
    fn default() -> Self {
        Self::Method
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptField {
    Pre,
    Post,
    /// The `tests` block (run after the post script, in its language).
    Tests,
}

impl Default for ScriptField {
    fn default() -> Self {
        Self::Pre
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptLang {
    Js,
    Python,
}

impl Default for ScriptLang {
    fn default() -> Self {
        Self::Js
    }
}

impl ScriptLang {
    fn label(&self) -> &'static str {
        match self {
            ScriptLang::Js => "js",
            ScriptLang::Python => "python",
        }
    }
    fn next(self) -> ScriptLang {
        match self {
            ScriptLang::Js => ScriptLang::Python,
            ScriptLang::Python => ScriptLang::Js,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KvPair {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// An environment-profile var drawn as `********` (env vars only;
    /// headers / params never set it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

impl KvPair {
    fn new() -> Self {
        Self {
            key: String::new(),
            value: String::new(),
            enabled: true,
            secret: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct SavedRequest {
    pub name: String,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub pre_script: String,
    #[serde(default)]
    pub post_script: String,
    #[serde(default)]
    pub pre_lang: ScriptLang,
    #[serde(default)]
    pub post_lang: ScriptLang,
    #[serde(default)]
    pub headers: Vec<KvPair>,
    #[serde(default)]
    pub params: Vec<KvPair>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub body_kind: BodyKind,
    #[serde(default)]
    pub body_content_type: String,
    #[serde(default)]
    pub body_form: Vec<KvPair>,
    #[serde(default)]
    pub body_multipart: Vec<MultipartRow>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_follow_redirects")]
    pub follow_redirects: bool,
    #[serde(default = "default_max_redirects")]
    pub max_redirects: u32,
    /// GraphQL variables (JSON text) for a `GraphQL` body.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_variables: String,
    /// The folder the request sits in: `""` = the collection's root,
    /// `a/b` = folder `b` inside `a` (see `Collection::folders`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Free text: an import's docs and the blocks it could not map.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// In a linked collection: the file this came from, relative to the
    /// collection's `linked_path`. In a collection imported from a link
    /// (`Collection::source_url`, 7.7): the spec operation, `METHOD
    /// /path/{template}`. Empty = made in kludge.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_path: String,
    /// The content hash of `source_path` when it was last read (an
    /// operation: of the request the spec made of it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_hash: String,
    /// The Assert sub-tab: one check per line (`status == 200`, ...;
    /// grammar in `asserts.rs`). `#` lines and blank lines are skipped.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asserts: String,
    /// Responses saved with `e` in the response pane, oldest first
    /// (`D` diffs the current response against one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
    /// Bruno's `tests` block: `test(...)` calls run after the post script
    /// (in the post script's language; `scripts.rs`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tests: String,
    /// `vars:pre-request`: set before the request (over the profile).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars_pre: Vec<KvPair>,
    /// `vars:post-response`: `name: res.body.token` paths (or plain
    /// text) set into the profile after the response.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars_post: Vec<KvPair>,
}

/// A response saved as a named example on its request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Example {
    pub name: String,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
    /// Unix seconds.
    #[serde(default)]
    pub saved_at: i64,
}

fn default_timeout_ms() -> u64 { 30_000 }
fn default_follow_redirects() -> bool { true }
fn default_max_redirects() -> u32 { 10 }

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    #[default]
    None,
    Raw,
    Json,
    Form,
    Multipart,
    /// GraphQL: the request body editor holds a query (or mutation),
    /// the variables editor holds a JSON object. On send the request
    /// is forced to POST + `application/json` with body
    /// `{"query":..., "variables":...}`. Selecting this body kind
    /// overrides the user's method choice for the send — the method
    /// picker UI still shows whatever they had set so switching back
    /// to a non-GraphQL kind keeps the original.
    GraphQL,
}

impl BodyKind {
    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Raw => "Raw",
            Self::Json => "JSON",
            Self::Form => "Form",
            Self::Multipart => "Multipart",
            Self::GraphQL => "GraphQL",
        }
    }
    fn next(self) -> Self {
        match self {
            Self::None => Self::Raw,
            Self::Raw => Self::Json,
            Self::Json => Self::Form,
            Self::Form => Self::Multipart,
            Self::Multipart => Self::GraphQL,
            Self::GraphQL => Self::None,
        }
    }
    fn prev(self) -> Self {
        match self {
            Self::None => Self::GraphQL,
            Self::Raw => Self::None,
            Self::Json => Self::Raw,
            Self::Form => Self::Json,
            Self::Multipart => Self::Form,
            Self::GraphQL => Self::Multipart,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct MultipartRow {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub is_file: bool,
    #[serde(default)]
    pub content_type: String,
}

impl MultipartRow {
    fn new() -> Self {
        Self {
            enabled: true,
            name: String::new(),
            value: String::new(),
            is_file: false,
            content_type: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Auth {
    #[serde(default)]
    pub kind: AuthKind,
    #[serde(default)]
    pub bearer_token: String,
    #[serde(default)]
    pub basic_username: String,
    #[serde(default)]
    pub basic_password: String,
    #[serde(default)]
    pub api_key_name: String,
    #[serde(default)]
    pub api_key_value: String,
    #[serde(default)]
    pub api_key_in: ApiKeyLocation,
    #[serde(default)]
    pub oauth: OAuth2State,
    /// A token preset by key prefix (`JWT` for the profile's
    /// `JWT_OAUTH_*` keys, `kludge_oauth::discover`): set, the request
    /// sends `Authorization: Bearer <the preset's token>` instead of this
    /// auth. Request state; the token lives in `http/oauth_tokens`. On a
    /// folder's / the collection's auth it is inherited like the rest
    /// (`inherit::effective`); a request's own wins.
    #[serde(
        default,
        rename = "oauth_preset",
        skip_serializing_if = "String::is_empty"
    )]
    pub preset: String,
    /// NTLM: the domain (empty: `DOMAIN\user` in the username, else none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_domain: String,
    /// AWS SigV4: the access key id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_access_key_id: String,
    /// AWS SigV4: the secret access key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_secret_access_key: String,
    /// AWS SigV4: the session token (temporary credentials), optional.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_session_token: String,
    /// AWS SigV4: the region (`us-east-1`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_region: String,
    /// AWS SigV4: the service (`execute-api`, `s3`, ...).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_service: String,
}

/// An auth field outside the original Bearer / Basic / API key set (the
/// HTTP pass 2 kinds: NTLM's domain, SigV4's five).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AuthField {
    NtlmDomain,
    AwsAccessKey,
    AwsSecretKey,
    AwsSessionToken,
    AwsRegion,
    AwsService,
}

/// The SigV4 fields in the order the Auth sub-tab lists them.
pub(crate) const AWS_FIELDS: [AuthField; 5] = [
    AuthField::AwsAccessKey,
    AuthField::AwsSecretKey,
    AuthField::AwsSessionToken,
    AuthField::AwsRegion,
    AuthField::AwsService,
];

impl AuthField {
    fn label(self) -> &'static str {
        match self {
            AuthField::NtlmDomain => "Domain",
            AuthField::AwsAccessKey => "Access key",
            AuthField::AwsSecretKey => "Secret key",
            AuthField::AwsSessionToken => "Session tk",
            AuthField::AwsRegion => "Region",
            AuthField::AwsService => "Service",
        }
    }
    /// Drawn as `*`s.
    fn secret(self) -> bool {
        matches!(self, AuthField::AwsSecretKey | AuthField::AwsSessionToken)
    }
}

impl Auth {
    fn field(&self, f: AuthField) -> &String {
        match f {
            AuthField::NtlmDomain => &self.ntlm_domain,
            AuthField::AwsAccessKey => &self.aws_access_key_id,
            AuthField::AwsSecretKey => &self.aws_secret_access_key,
            AuthField::AwsSessionToken => &self.aws_session_token,
            AuthField::AwsRegion => &self.aws_region,
            AuthField::AwsService => &self.aws_service,
        }
    }
    fn field_mut(&mut self, f: AuthField) -> &mut String {
        match f {
            AuthField::NtlmDomain => &mut self.ntlm_domain,
            AuthField::AwsAccessKey => &mut self.aws_access_key_id,
            AuthField::AwsSecretKey => &mut self.aws_secret_access_key,
            AuthField::AwsSessionToken => &mut self.aws_session_token,
            AuthField::AwsRegion => &mut self.aws_region,
            AuthField::AwsService => &mut self.aws_service,
        }
    }
}

impl Auth {
    /// No auth of its own to give (`None` or `Inherit`, and no token
    /// preset): a folder or collection with this passes its parent's
    /// through. A preset alone is an auth (it replaces the kind on a send).
    pub fn is_unset(&self) -> bool {
        matches!(self.kind, AuthKind::None | AuthKind::Inherit) && self.preset.trim().is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct OAuth2State {
    #[serde(default)]
    pub grant: OAuthGrant,
    #[serde(default)]
    pub token_url: String,
    #[serde(default)]
    pub auth_url: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub redirect_uri: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub pkce: bool,
    #[serde(default)]
    pub auth_code: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_at: i64,
    /// The `oauth::manual_cache_key` (the resolved token URL, client,
    /// secret, grant, scope, user and password) the tokens above were
    /// fetched or cached under: a send under a profile that resolves
    /// another key ignores them (`oauth::own_tokens`). Empty from an older
    /// build: not trusted while a token URL is set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token_key: String,
    #[serde(default)]
    pub last_state: String,
    #[serde(default)]
    pub last_code_verifier: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OAuthGrant {
    #[default]
    ClientCredentials,
    Password,
    AuthorizationCode,
    /// A refresh token you already have: `f` (or a send, when the token
    /// expired) trades it for an access token.
    RefreshToken,
}

impl OAuthGrant {
    fn label(self) -> &'static str {
        match self {
            Self::ClientCredentials => "Client credentials",
            Self::Password => "Password",
            Self::AuthorizationCode => "Authorization code",
            Self::RefreshToken => "Refresh token",
        }
    }
    fn next(self) -> Self {
        match self {
            Self::ClientCredentials => Self::Password,
            Self::Password => Self::AuthorizationCode,
            Self::AuthorizationCode => Self::RefreshToken,
            Self::RefreshToken => Self::ClientCredentials,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    #[default]
    None,
    /// Use the innermost folder's auth, else the collection's (see
    /// `inherit.rs`); none when neither sets one.
    Inherit,
    Bearer,
    Basic,
    ApiKey,
    OAuth2,
    /// RFC 7616 Digest: a challenge round trip (`auth/digest.rs`).
    Digest,
    /// NTLM (NTLMv2): a three-message handshake (`auth/ntlm.rs`).
    Ntlm,
    /// AWS Signature Version 4 (`auth/mod.rs`, `kludge-sigv4`).
    #[serde(rename = "awsv4")]
    AwsV4,
}

/// Every auth kind in `t` order (the selector line).
pub(crate) const AUTH_KINDS: [AuthKind; 9] = [
    AuthKind::None,
    AuthKind::Inherit,
    AuthKind::Bearer,
    AuthKind::Basic,
    AuthKind::ApiKey,
    AuthKind::OAuth2,
    AuthKind::Digest,
    AuthKind::Ntlm,
    AuthKind::AwsV4,
];

impl AuthKind {
    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Inherit => "Inherit",
            Self::Bearer => "Bearer",
            Self::Basic => "Basic",
            Self::ApiKey => "API key",
            Self::OAuth2 => "OAuth 2.0",
            Self::Digest => "Digest",
            Self::Ntlm => "NTLM",
            Self::AwsV4 => "AWS SigV4",
        }
    }
    fn next(self) -> Self {
        let i = AUTH_KINDS.iter().position(|k| *k == self).unwrap_or(0);
        AUTH_KINDS[(i + 1) % AUTH_KINDS.len()]
    }
    fn prev(self) -> Self {
        let i = AUTH_KINDS.iter().position(|k| *k == self).unwrap_or(0);
        AUTH_KINDS[(i + AUTH_KINDS.len() - 1) % AUTH_KINDS.len()]
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

impl ApiKeyLocation {
    fn label(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Query => "query",
        }
    }
    fn toggled(self) -> Self {
        match self {
            Self::Header => Self::Query,
            Self::Query => Self::Header,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Collection {
    pub name: String,
    #[serde(default)]
    pub requests: Vec<SavedRequest>,
    #[serde(default)]
    pub vars: Vec<KvPair>,
    /// Every folder as a `/`-separated path, in display order (a
    /// folder's children follow their order here). Requests name theirs
    /// in `SavedRequest::folder`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// A linked Bruno folder (canonical path): `R` re-reads it. Empty =
    /// not linked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub linked_path: String,
    /// The OpenAPI definition URL `kludge http import <url>` fetched
    /// (7.7): an import of the same definition URL updates this collection
    /// (`import::merge_spec`). Empty = not imported from a link.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_url: String,
    /// The definition's server URL (`BASE`) at the last import from
    /// `source_url`: a re-import refreshes `BASE` only while it still
    /// holds this value (the user's own value is kept).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_base: String,
    /// Auth every request set to `Inherit` gets unless a folder sets one.
    #[serde(default, skip_serializing_if = "Auth::is_unset")]
    pub auth: Auth,
    /// Headers every request gets unless it (or a folder) sets the name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KvPair>,
    /// Per folder (by path): the auth, headers and vars its requests
    /// inherit (`inherit.rs`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folder_settings: BTreeMap<String, inherit::FolderSettings>,
    /// `collection.bru`'s `script:pre-request` (JavaScript): runs before
    /// every request's own, ahead of the folders'.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_script: String,
    /// `script:post-response`: after every request's and its folders'.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_script: String,
    /// `tests`: after every request's and its folders' tests.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tests: String,
}

impl Collection {
    /// Make `folders` list every folder a request names, with its
    /// parents, each once.
    pub fn normalize(&mut self) {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut out: Vec<String> = Vec::with_capacity(self.folders.len());
        let mut add = |f: &str, out: &mut Vec<String>| {
            let mut acc = String::new();
            for seg in f.split('/').filter(|s| !s.is_empty()) {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(seg);
                if seen.insert(acc.clone()) {
                    out.push(acc.clone());
                }
            }
        };
        for f in &self.folders {
            add(f, &mut out);
        }
        for r in &self.requests {
            add(&r.folder, &mut out);
        }
        self.folders = out;
    }
}

/// The tab's copy of one profile (the rows live in
/// `kludge_storage::EnvStore`, shared with the Settings tab): its `http`
/// and `env` parts as stored, and its cookie jar parsed. The sidebar's
/// Profiles view edits a [`ProfileGrid`] of it, not this.
#[derive(Clone, Default)]
pub struct Env {
    pub name: String,
    pub http: Vec<EnvVar>,
    pub env: Vec<EnvVar>,
    pub cookies: Vec<StoredCookie>,
}

impl Env {
    fn from_profile(p: EnvProfile) -> Self {
        Self {
            cookies: p
                .cookies
                .into_iter()
                .filter_map(|c| serde_json::from_value(c).ok())
                .collect(),
            name: p.name,
            http: p.http,
            env: p.env,
        }
    }

    fn cookie_values(&self) -> Vec<serde_json::Value> {
        self.cookies
            .iter()
            .filter_map(|c| serde_json::to_value(c).ok())
            .collect()
    }

    fn to_profile(&self) -> EnvProfile {
        EnvProfile {
            name: self.name.clone(),
            http: self.http.clone(),
            env: self.env.clone(),
            cookies: self.cookie_values(),
        }
    }

    /// Every var, both parts.
    fn all_vars(&self) -> impl Iterator<Item = &EnvVar> {
        self.http.iter().chain(self.env.iter())
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

enum Prompt {
    NewRequest(String),
    NewCollection(String),
    NewEnv(String),
    /// `d` in the tree: delete this (y / n).
    TreeDelete(TreeTarget),
    /// `x` on a request tab with unsaved edits (y / n).
    CloseTab,
    /// `Enter` on a collection / folder: run its requests (y / n; `o`
    /// the options form).
    Run(TreeTarget),
    /// `X` in the Cookies view: empty the jar (y / n).
    ClearJar,
    /// `d` on a provider row: delete its saved entry (`y`; any other key
    /// cancels).
    ProviderDelete(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KvWhich {
    Headers,
    Params,
    Form,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KvColumn {
    Key,
    Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MultipartColumn {
    Name,
    Value,
    ContentType,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OAuthField {
    Grant,
    /// A named token preset (`kludge-oauth`): replaces the fields below.
    Preset,
    TokenUrl,
    AuthUrl,
    ClientId,
    ClientSecret,
    Username,
    Password,
    RedirectUri,
    Scope,
    Pkce,
    AuthCode,
    AccessToken,
    RefreshToken,
}

impl OAuthField {
    fn label(self) -> &'static str {
        match self {
            Self::Grant => "Grant",
            Self::Preset => "Preset token",
            Self::TokenUrl => "Token URL",
            Self::AuthUrl => "Auth URL",
            Self::ClientId => "Client ID",
            Self::ClientSecret => "Client secret",
            Self::Username => "Username",
            Self::Password => "Password",
            Self::RedirectUri => "Redirect URI",
            Self::Scope => "Scope",
            Self::Pkce => "PKCE",
            Self::AuthCode => "Auth code",
            Self::AccessToken => "Access token",
            Self::RefreshToken => "Refresh token",
        }
    }
    fn is_editable_text(self) -> bool {
        !matches!(
            self,
            Self::Grant | Self::Preset | Self::Pkce | Self::AccessToken | Self::RefreshToken
        )
    }
}

fn oauth_visible_fields(grant: OAuthGrant) -> Vec<OAuthField> {
    let common_top = vec![OAuthField::Grant, OAuthField::Preset];
    let common_bottom = vec![OAuthField::AccessToken, OAuthField::RefreshToken];
    let mut v = common_top;
    match grant {
        OAuthGrant::ClientCredentials => {
            v.extend([
                OAuthField::TokenUrl,
                OAuthField::ClientId,
                OAuthField::ClientSecret,
                OAuthField::Scope,
            ]);
        }
        OAuthGrant::Password => {
            v.extend([
                OAuthField::TokenUrl,
                OAuthField::ClientId,
                OAuthField::ClientSecret,
                OAuthField::Username,
                OAuthField::Password,
                OAuthField::Scope,
            ]);
        }
        OAuthGrant::AuthorizationCode => {
            v.extend([
                OAuthField::AuthUrl,
                OAuthField::TokenUrl,
                OAuthField::ClientId,
                OAuthField::ClientSecret,
                OAuthField::RedirectUri,
                OAuthField::Scope,
                OAuthField::Pkce,
                OAuthField::AuthCode,
            ]);
        }
        OAuthGrant::RefreshToken => {
            v.extend([
                OAuthField::TokenUrl,
                OAuthField::ClientId,
                OAuthField::ClientSecret,
                OAuthField::Scope,
            ]);
        }
    }
    v.extend(common_bottom);
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EditTarget {
    Url,
    Body,
    BodyContentType,
    /// JSON variables editor (visible only in GraphQL body mode).
    BodyVariables,
    PreScript,
    PostScript,
    KvCell {
        which: KvWhich,
        row: usize,
        column: KvColumn,
    },
    MultipartCell {
        row: usize,
        column: MultipartColumn,
    },
    AuthBearer,
    AuthBasicUsername,
    AuthBasicPassword,
    AuthApiKeyName,
    AuthApiKeyValue,
    /// NTLM's domain or a SigV4 field.
    AuthExtra(AuthField),
    OAuth(OAuthField),
    SettingsTimeout,
    SettingsMaxRedirects,
    /// The Assert sub-tab's checks (the vim buffer).
    Asserts,
    /// The Scripts sub-tab's `tests` block.
    TestsScript,
    /// The Vars sub-tab (`vars:pre-request` / `vars:post-response` as
    /// `.bru` blocks).
    Vars,
    /// The Docs sub-tab (`SavedRequest::notes`).
    Docs,
    /// A collection's / folder's inherited settings (the tree's `e`; the
    /// buffer knows which, `BodyEdit::settings`).
    Inherited,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SidebarRef {
    Collection { col: usize },
    Request { col: usize, req: usize },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SidebarRow {
    Collection { col: usize },
    /// `folder` indexes `Collection::folders`.
    Folder {
        col: usize,
        folder: usize,
    },
    Request {
        col: usize,
        req: usize,
    },
}

#[derive(Clone)]
#[allow(dead_code)]
struct DoneResponse {
    method: String,
    url: String,
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
    body: String,
    truncated: bool,
    elapsed_ms: u128,
    size_bytes: usize,
    /// The body laid out for the view (built on the send worker).
    doc: Arc<response::RespDoc>,
    /// The Assert sub-tab's checks, run on the send worker.
    checks: Vec<asserts::Outcome>,
    /// `Esc` stopped a streamed body: what arrived is all there is.
    stopped: bool,
    /// The history entry this response is (`D` leaves it out of the
    /// picker).
    history_ts: Option<i64>,
}

enum ResponseState {
    None,
    Pending { method: String, url: String },
    /// A chunked / SSE body arriving (`stream.rs`).
    Streaming(stream::Streaming),
    Done(DoneResponse),
    Error(String),
}

impl Default for ResponseState {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Default)]
struct ScriptOutput {
    ran: bool,
    lang: Option<ScriptLang>,
    stdout: String,
    stderr: String,
    status: i32,
}

#[derive(Default, Clone)]
struct ScriptLogs {
    pre: ScriptOutput,
    post: ScriptOutput,
}

enum SendMsg {
    /// A streamed response's status and headers (the body follows).
    Head {
        status: u16,
        status_text: String,
        headers: Vec<(String, String)>,
        /// When the send started (the elapsed counter's zero).
        started: Instant,
    },
    /// More of a streamed body.
    Chunk(String),
    Done {
        response: DoneResponse,
        pre_log: ScriptOutput,
        post_log: ScriptOutput,
        env_updates: Vec<(String, String)>,
        /// A token refreshed before the request (or why it failed).
        oauth: Option<(AuthSrc, Result<oauth::Refreshed, String>)>,
        /// The preset token this send used (never the token itself).
        preset: Option<oauth::PresetOutcome>,
        /// `bru.setNextRequest` / `stopExecution` (the runner's).
        flow: scripts::Flow,
    },
    Error {
        message: String,
        pre_log: ScriptOutput,
        post_log: ScriptOutput,
        env_updates: Vec<(String, String)>,
        oauth: Option<(AuthSrc, Result<oauth::Refreshed, String>)>,
        preset: Option<oauth::PresetOutcome>,
        flow: scripts::Flow,
    },
}

/// A finished profile load: the tab's write count when it started, and
/// every profile.
type EnvLoad = (u64, Result<Vec<EnvProfile>, String>);

/// Where a send's auth came from: refreshed OAuth tokens go back there.
#[derive(Clone, Debug, PartialEq, Eq)]
enum AuthSrc {
    Request,
    /// A folder's settings (by path).
    Folder(String),
    Collection,
}

pub struct HttpTab {
    kv: Arc<dyn KvStore>,
    rt: Handle,

    collections: Vec<Collection>,
    expanded: Vec<bool>,

    /// Every environment profile (from `env_store`, loaded off-thread),
    /// and the index of this session's active one.
    envs: Vec<Env>,
    active_env: Option<usize>,
    env_store: EnvStore,
    /// This session's HTTP profile (`{{KEY}}`, cookies, history): the
    /// app profile (`Tab::profile_changed`, the shell's: one per session)
    /// unless `http_override` pins another.
    env_active: String,
    /// Set by the first `profile_changed`: until then nothing is loaded.
    env_ready: bool,
    /// An off-thread `EnvStore::load_all`, tagged with `env_writes` at
    /// the time it started.
    env_rx: Option<mpsc::Receiver<EnvLoad>>,
    /// A load is wanted but can't merge yet (one in flight).
    env_reload_wanted: bool,
    /// Profile writes made by this tab; a load that started before the
    /// latest one is stale.
    env_writes: u64,
    /// `kludge_storage::env_generation()` last acted on.
    env_gen: u64,
    /// Posted for the shell (`TabAction::SetProfile`).
    pending: Option<TabAction>,
    /// The session this tab belongs to: its scripts get
    /// `SessionCtx::child_env` (the active profile's `env` part).
    ctx: SessionCtx,

    /// The sidebar's top tabs: `Collections | Profiles` (`H` / `L`).
    side_view: SideView,
    /// In the Profiles view: the list or the grid below it has the keys.
    prof_focus: ProfFocus,
    /// The Profiles list's cursor (an index into `envs`).
    prof_cursor: usize,
    /// The profile under `prof_cursor`, in the shared grid.
    prof_grid: Option<ProfileGrid>,
    /// `R`: the profile's raw `.env` text in the vim buffer, drawn over
    /// the request / response panes; the keys written as `********`.
    prof_raw: Option<profiles::RawEdit>,
    /// `I` / `E` file work, off the key path.
    prof_io: Option<mpsc::Receiver<ProfIo>>,
    /// The clipboard for the grid's `y` / `p` (tests inject one).
    clip: Box<dyn Clip>,
    /// The Collections tree: folds, forms, the move picker, the yank
    /// slot, file jobs and the linked-folder watcher.
    tree: TreeState,
    /// The collection-vars grid under the tree.
    coll_vars: Option<coll_vars::CollVars>,
    /// The sidebar's providers checkbox and list (`[http.providers]`).
    providers: providers::ProvidersState,
    /// This session's app profile (the tab bar's, whose `env` part the
    /// session's processes get), from `Tab::profile_changed`.
    app_profile: String,
    /// The HTTP profile (`{{KEY}}`, cookies) when it does not follow the
    /// app profile: `Enter` in the Profiles list sets it, `=` clears it.
    /// Per session, not persisted.
    http_override: Option<String>,

    focused: Pane,
    edit_target: Option<EditTarget>,
    edit_cursor: usize,
    history_open: bool,
    history_cursor: usize,
    history_cache: Vec<history::HistoryEntry>,
    /// The history overlay's search, collection filter and clear question.
    hist: history::HistState,
    /// `[http] history_body_kb`: response bodies kept per history entry.
    history_body_kb: usize,
    /// The sidebar's Cookies view.
    cookie_view: cookies::CookieView,
    /// A pass-2 popup (cookie / run / export form, a picker): over the
    /// whole tab, with every key.
    popup: Option<popup::Popup>,

    method_idx: usize,
    url: String,
    headers: Vec<KvPair>,
    params: Vec<KvPair>,
    body: String,
    pre_script: String,
    post_script: String,
    pre_lang: ScriptLang,
    post_lang: ScriptLang,
    /// The Assert sub-tab's text (one check per line).
    asserts: String,
    /// The Scripts sub-tab's `tests` block.
    tests: String,
    /// The Docs sub-tab (the request's notes).
    notes: String,
    /// The Vars sub-tab.
    vars_pre: Vec<KvPair>,
    vars_post: Vec<KvPair>,
    current: Option<SidebarRef>,
    dirty: bool,
    /// Dirty, and the stored request changed underneath since the tab
    /// loaded it (another window saved it): the chip shows `+!` and `S`
    /// overwrites (`follow_store`).
    elsewhere: bool,

    sidebar_cursor: usize,
    request_tab: usize,
    response_tab: usize,
    headers_cursor: usize,
    params_cursor: usize,
    form_cursor: usize,
    auth_cursor: usize,
    settings_cursor: usize,
    body_kind: BodyKind,
    body_content_type: String,
    /// JSON variables for GraphQL requests (used only when
    /// `body_kind == GraphQL`). Parsed on send; if it doesn't parse
    /// to a JSON object we fall back to an empty `{}` so a
    /// malformed line never breaks the request silently — the
    /// failure surfaces as an error status the user can see.
    body_variables: String,
    body_form: Vec<KvPair>,
    body_multipart: Vec<MultipartRow>,
    multipart_cursor: usize,
    auth: Auth,
    timeout_ms: u64,
    follow_redirects: bool,
    max_redirects: u32,

    url_field: UrlField,
    script_field: ScriptField,

    response: ResponseState,
    /// The response view (cursor, folds, search, full size) of the
    /// active request tab.
    resp_view: response::RespView,
    script_logs: ScriptLogs,
    send_rx: Option<mpsc::Receiver<SendMsg>>,
    /// The send's task, so `Esc` can stop a streamed body.
    send_abort: Option<tokio::task::AbortHandle>,
    /// A manual `f` fetch: the cache key it runs for, and its answer.
    oauth_rx: Option<mpsc::Receiver<(String, OAuthMsg)>>,

    /// Folder / collection runs (`Enter` on one in the tree) and their
    /// kept results.
    runner: runner::Runner,
    /// What `resp_form`'s Enter does.
    resp_form_kind: resp_tools::RespFormKind,

    /// A multi-line field open in the vim buffer (over the request pane).
    body_edit: Option<body_edit::BodyEdit>,
    /// `s` in the response view: the path form.
    resp_form: Option<kludge_tab_api::Form>,
    /// The `s` write, off the key path.
    resp_io: Option<mpsc::Receiver<Result<String, String>>>,
    /// `g` pressed: `gt` / `gT` switch request tabs, `gg` is the old `g`.
    g_pending: bool,
    /// The next send's auth instead of the saved one (`send --edit`'s
    /// `auth`, the `w` picker); taken by that send, never saved.
    pub(crate) send_auth: Option<request_edit::AuthOverride>,
    /// What the history row of the send in flight records as its auth
    /// (`AuthOverride::recorded`: the preset, or `Bearer ********`).
    pub(crate) sent_auth: Option<Auth>,
    /// An entry's vars (8.1): over the profile's and the collection's in
    /// the `{{KEY}}` map (`vars_map_for`), under the request's own; set
    /// for one send / show (`--entry`, the picker's `Enter`), else empty.
    pub(crate) entry_vars: BTreeMap<String, String>,
    /// `--entry <name>` of a headless call: applied by `load_path`.
    pub(crate) cli_entry: Option<String>,
    /// `--var` keys of a headless call: an entry never overrides them.
    pub(crate) cli_var_keys: Vec<String>,
    /// The key / value tables' column cursor (`Left` / `Right`); `e` /
    /// `Enter` edit that cell.
    kv_col: KvColumn,
    /// The last key that may have edited a tab; the strip is saved once
    /// they have been quiet for a moment (`tabs::save_strip_if_quiet`).
    strip_touched: Option<Instant>,

    prompt: Option<Prompt>,
    dd_pending: bool,
    /// `y`-prefix chord state for URL copy. `Y` is a one-key shortcut
    /// for "copy full URL"; `y` then `h`/`p`/`q`/`y` copies the host /
    /// path / query / full URL respectively. Cleared on any other key.
    yank_pending: bool,
    status: Option<(String, StatusKind)>,
    /// `status` holds what an `open_target` wrote: the next target of the
    /// same open joins it (`open_target.rs`). Cleared by any key.
    open_note: bool,

    /// Open request slots, analogous to the editor's `Vec<Buffer>`.
    /// Each `RequestSlot` is a snapshot of the per-request fields
    /// (URL, method, body, response, cursors, …). The "live" fields
    /// above are the working copy for `slots[active_slot]`; switching
    /// slots calls `save_active_into_slot` then `load_from_slot`, so
    /// the user sees the saved state.
    ///
    /// `slots` is non-empty after `new()` (a single default slot is
    /// auto-created). Closing the last slot resets it to default
    /// instead of removing it, so the empty state still works.
    slots: Vec<RequestSlot>,
    active_slot: usize,

    /// Active WebSocket session. Created when `s` is hit with method
    /// = `WS`; replaces the normal HTTP response pane with a
    /// streaming transcript. Set back to `None` on disconnect.
    /// Intentionally not part of `RequestSlot` for v2.0 — slot
    /// switching while a WS is open would silently leak the socket;
    /// instead WS state lives at the tab level and any send
    /// (HTTP-or-WS) closes the existing connection first.
    ws_session: Option<WsSession>,

    /// Token presets (`kludge-oauth`): the Headers tab's virtual
    /// `Authorization` row has the keys (above the first header).
    preset_row_focus: bool,
    /// `f` on a preset: the fetch's outcome (never the token).
    /// With the outcome, ` from folder <path>` / ` from collection <name>`
    /// for an inherited preset (empty: the request's own).
    preset_rx: Option<mpsc::Receiver<Result<(oauth::PresetOutcome, String), String>>>,
    /// Token expiries this session has seen, by cache key; dropped when
    /// `oauth::tokens_generation` moves (another session fetched or
    /// cleared one).
    preset_memo: std::collections::HashMap<String, i64>,
    preset_gen: u64,
    /// The periodic token prune's last-run stamp (`oauth::PRUNE_STAMP`,
    /// shared by every session; `None` turns the prune off - the crate's
    /// own tests, which give a tab a private stamp to test it).
    prune_stamp: Option<oauth::PruneStamp>,
    /// The prune running on its `kludge-http-tokens` thread.
    prune_job: Option<std::thread::JoinHandle<oauth::Pruned>>,
}

/// Active WebSocket session driving the response pane. The actual
/// I/O lives on tokio tasks spawned in `start_ws_session`; this
/// struct holds the cross-thread channels + UI-side state.
struct WsSession {
    /// URL we connected to (or are connecting to). Frozen at spawn.
    url: String,
    status: WsStatus,
    messages: Vec<WsMessage>,
    /// Outbound sender — push a `String` and the writer task forwards
    /// it as a Text frame. `None` once the writer has shut down.
    outbound_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// Inbound receiver — every Open / Closed / Inbound / Error
    /// event lands here and is drained on tick by `drain_ws`.
    rx: mpsc::Receiver<WsServerMsg>,
    /// Live edit buffer for the bottom input bar. `editing` toggles
    /// whether typed chars extend it vs. navigate the response pane.
    input: String,
    editing: bool,
}

#[derive(Clone, Debug)]
enum WsStatus {
    Connecting,
    Open,
    Closed(String),
    Error(String),
}

#[derive(Clone, Debug)]
enum WsMessage {
    System(String),
    Sent(String),
    Received(String),
}

#[derive(Debug)]
enum WsServerMsg {
    Status(WsStatus),
    Inbound(String),
}

/// Snapshot of every per-request field on `HttpTab`. We keep the
/// "live" copy on the tab itself (so no call-site changes vs. the
/// pre-Phase-6 code) and mirror to / from a slot when the user
/// switches slots via `]` / `[` / slot-bar click. The full per-slot
/// ownership refactor (every `self.<field>` access becoming
/// `self.slots[self.active_slot].<field>`) is a v2 concern.
#[derive(Default)]
struct RequestSlot {
    method_idx: usize,
    url: String,
    headers: Vec<KvPair>,
    params: Vec<KvPair>,
    body: String,
    pre_script: String,
    post_script: String,
    pre_lang: ScriptLang,
    post_lang: ScriptLang,
    asserts: String,
    tests: String,
    notes: String,
    vars_pre: Vec<KvPair>,
    vars_post: Vec<KvPair>,
    current: Option<SidebarRef>,
    dirty: bool,
    elsewhere: bool,
    edit_target: Option<EditTarget>,
    edit_cursor: usize,
    request_tab: usize,
    response_tab: usize,
    headers_cursor: usize,
    params_cursor: usize,
    form_cursor: usize,
    auth_cursor: usize,
    settings_cursor: usize,
    body_kind: BodyKind,
    body_content_type: String,
    body_variables: String,
    body_form: Vec<KvPair>,
    body_multipart: Vec<MultipartRow>,
    multipart_cursor: usize,
    auth: Auth,
    timeout_ms: u64,
    follow_redirects: bool,
    max_redirects: u32,
    url_field: UrlField,
    script_field: ScriptField,
    response: ResponseState,
    resp_view: response::RespView,
    script_logs: ScriptLogs,
    send_rx: Option<mpsc::Receiver<SendMsg>>,
    send_abort: Option<tokio::task::AbortHandle>,
    oauth_rx: Option<mpsc::Receiver<(String, OAuthMsg)>>,
}

impl RequestSlot {
    /// An empty request tab with the request defaults (`Default` would
    /// give a 0 ms timeout and no redirects).
    fn fresh() -> Self {
        Self {
            timeout_ms: default_timeout_ms(),
            follow_redirects: default_follow_redirects(),
            max_redirects: default_max_redirects(),
            ..Self::default()
        }
    }
}

enum OAuthMsg {
    Done {
        access_token: String,
        refresh_token: String,
        expires_in: i64,
    },
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StatusKind {
    Info,
    Error,
}

impl HttpTab {
    /// An HTTP tab over `kv`, running sends on `rt`, for the session `ctx`.
    pub fn new(kv: Arc<dyn KvStore>, rt: Handle, ctx: &SessionCtx) -> Self {
        let collections = load_collections(&*kv);
        // The tree starts collapsed (`[http] tree_start`, applied by the
        // first `config_changed`, may open it or restore it).
        let expanded = vec![false; collections.len()];
        let env_store = EnvStore::new(kv.clone());

        let mut t = Self {
            kv,
            rt,
            collections,
            expanded,
            envs: Vec::new(),
            active_env: None,
            env_store,
            env_active: kludge_storage::DEFAULT_PROFILES[0].to_string(),
            env_ready: false,
            env_rx: None,
            env_reload_wanted: false,
            env_writes: 0,
            env_gen: kludge_storage::env_generation(),
            pending: None,
            ctx: ctx.clone(),
            side_view: SideView::Collections,
            prof_focus: ProfFocus::List,
            prof_cursor: 0,
            prof_grid: None,
            prof_raw: None,
            prof_io: None,
            // This crate's tests never reach the real clipboard.
            #[cfg(not(test))]
            clip: Box::new(profiles::SystemClip),
            #[cfg(test)]
            clip: Box::new(test_support::MemClip::default()),
            tree: TreeState::new(),
            coll_vars: None,
            providers: providers::ProvidersState::default(),
            app_profile: kludge_storage::DEFAULT_PROFILES[0].to_string(),
            http_override: None,
            focused: Pane::Sidebar,
            edit_target: None,
            edit_cursor: 0,
            history_open: false,
            history_cursor: 0,
            history_cache: Vec::new(),
            hist: history::HistState::default(),
            history_body_kb: 256,
            cookie_view: cookies::CookieView::default(),
            popup: None,
            method_idx: 0,
            url: String::new(),
            headers: Vec::new(),
            params: Vec::new(),
            body: String::new(),
            pre_script: String::new(),
            post_script: String::new(),
            pre_lang: ScriptLang::Js,
            post_lang: ScriptLang::Js,
            asserts: String::new(),
            tests: String::new(),
            notes: String::new(),
            vars_pre: Vec::new(),
            vars_post: Vec::new(),
            current: None,
            dirty: false,
            elsewhere: false,
            sidebar_cursor: 0,
            request_tab: 0,
            response_tab: 0,
            headers_cursor: 0,
            params_cursor: 0,
            form_cursor: 0,
            auth_cursor: 0,
            settings_cursor: 0,
            body_kind: BodyKind::default(),
            body_content_type: String::new(),
            body_variables: String::new(),
            body_form: Vec::new(),
            body_multipart: Vec::new(),
            multipart_cursor: 0,
            auth: Auth::default(),
            timeout_ms: 30_000,
            follow_redirects: true,
            max_redirects: 10,
            url_field: UrlField::Method,
            script_field: ScriptField::Pre,
            response: ResponseState::None,
            resp_view: response::RespView::default(),
            script_logs: ScriptLogs::default(),
            send_rx: None,
            send_abort: None,
            oauth_rx: None,
            runner: runner::Runner::new(),
            resp_form_kind: resp_tools::RespFormKind::Save,
            body_edit: None,
            resp_form: None,
            resp_io: None,
            g_pending: false,
            send_auth: None,
            sent_auth: None,
            entry_vars: BTreeMap::new(),
            cli_entry: None,
            cli_var_keys: Vec::new(),
            kv_col: KvColumn::Key,
            strip_touched: None,
            prompt: None,
            dd_pending: false,
            yank_pending: false,
            status: None,
            open_note: false,
            slots: vec![RequestSlot::fresh()],
            active_slot: 0,
            ws_session: None,
            preset_row_focus: false,
            preset_rx: None,
            preset_memo: std::collections::HashMap::new(),
            preset_gen: oauth::tokens_generation(),
            prune_stamp: (!cfg!(test)).then(|| oauth::PRUNE_STAMP.clone()),
            prune_job: None,
        };
        t.fold_all(false);
        t.sidebar_cursor = 0;
        t.load_provider_entries();
        t.restore_strip();
        t
    }

    // -----------------------------------------------------------------
    // Slots — swap-on-switch model. The "live" per-request fields above
    // are the working copy for `slots[active_slot]`. `save_active_into_slot`
    // snapshots them into the current slot; `load_from_slot` restores a
    // different slot's snapshot into the live fields. Single funnel
    // (`switch_slot`) for both halves of the swap.
    // -----------------------------------------------------------------

    fn save_active_into_slot(&mut self) {
        let idx = self.active_slot;
        let Some(slot) = self.slots.get_mut(idx) else { return };
        with_http_slot_fields!(slot_sync_save_body! { self, slot });
    }

    fn load_from_slot(&mut self, idx: usize) {
        let Some(slot) = self.slots.get_mut(idx) else { return };
        with_http_slot_fields!(slot_sync_load_body! { self, slot });
        self.active_slot = idx;
    }

    /// Save the current live fields into `slots[active_slot]`, then
    /// load `slots[idx]` into the live fields. No-op when `idx` is
    /// out of range or already active.
    fn switch_slot(&mut self, idx: usize) {
        if idx >= self.slots.len() || idx == self.active_slot {
            return;
        }
        self.save_active_into_slot();
        self.load_from_slot(idx);
    }

    /// Open a fresh empty slot and switch to it. Used by
    /// Shift+Enter / `o` in the sidebar to keep the current request
    /// visible in its own slot while opening a new one.
    fn new_slot(&mut self) {
        self.save_active_into_slot();
        self.slots.push(RequestSlot::fresh());
        let new_idx = self.slots.len() - 1;
        self.load_from_slot(new_idx);
    }

    /// Close `slots[active_slot]` and switch to the next slot
    /// (wrapping to the previous if we closed the last one). The
    /// last slot is never actually removed — it just resets to
    /// `default()` so the empty state still works.
    fn close_active_slot(&mut self) {
        // A send still going (a stream) goes with its tab.
        if let Some(h) = self.send_abort.take() {
            h.abort();
        }
        if self.slots.len() <= 1 {
            // Last slot — reset instead of remove so the tab still
            // has a slot to live in.
            let idx = self.active_slot;
            if let Some(slot) = self.slots.get_mut(idx) {
                *slot = RequestSlot::fresh();
            }
            // Wipe the live fields too.
            self.load_from_slot(idx);
            return;
        }
        let removed = self.active_slot;
        self.slots.remove(removed);
        // Discard the live fields tied to the removed slot; pull in
        // whichever slot now sits at the (clamped) index.
        let next = removed.min(self.slots.len() - 1);
        self.active_slot = next;
        // load_from_slot will overwrite the live fields without
        // saving them first — that's what we want here (the slot
        // we'd save into is the one we just removed).
        self.load_from_slot(next);
    }

    /// Cycle slots by `delta` (1 forward, -1 backward). Wraps.
    fn cycle_slot(&mut self, delta: i32) {
        let n = self.slots.len() as i32;
        if n <= 1 {
            return;
        }
        let next = ((self.active_slot as i32 + delta).rem_euclid(n)) as usize;
        self.switch_slot(next);
    }

    /// Show `body` (with `headers` and `status`) as the active request
    /// tab's response, as if a send had just returned it. Nothing is sent:
    /// for tests and kludge-core's glyph guard.
    #[doc(hidden)]
    pub fn show_response(&mut self, status: u16, headers: Vec<(String, String)>, body: &str) {
        let doc = Arc::new(response::RespDoc::build(body, &headers));
        self.resp_view = response::RespView::for_doc(&doc, self.resp_view.full);
        self.response = ResponseState::Done(DoneResponse {
            method: METHODS[self.method_idx].to_string(),
            url: self.url.clone(),
            status,
            status_text: "OK".into(),
            headers,
            body: body.to_string(),
            truncated: false,
            elapsed_ms: 0,
            size_bytes: body.len(),
            doc,
            checks: Vec::new(),
            stopped: false,
            history_ts: None,
        });
    }

    /// The Assert sub-tab's `text`, run against the response on show (as a
    /// send would on its worker). For kludge-core's glyph guard.
    #[doc(hidden)]
    pub fn show_checks(&mut self, text: &str) {
        self.asserts = text.to_string();
        if let ResponseState::Done(d) = &mut self.response {
            d.checks = asserts::run(
                text,
                &asserts::Resp {
                    status: d.status,
                    time_ms: d.elapsed_ms,
                    size: d.size_bytes,
                    headers: &d.headers,
                    body: &d.body,
                },
            );
        }
        self.focused = Pane::Request;
        self.request_tab = REQUEST_TABS
            .iter()
            .position(|t| *t == "Assert")
            .unwrap_or(0);
    }

    /// The request pane on sub-tab `tab` with sample docs, request vars,
    /// tests and script-test results. For kludge-core's glyph guard.
    #[doc(hidden)]
    pub fn show_scripting_sample(&mut self, tab: &str) {
        self.notes = "# Get a user\n\nReturns one user by id.".into();
        self.vars_pre = vec![KvPair {
            key: "greeting".into(),
            value: "hi".into(),
            enabled: true,
            secret: false,
        }];
        self.vars_post = vec![KvPair {
            key: "token".into(),
            value: "res.body.token".into(),
            enabled: true,
            secret: false,
        }];
        self.tests = "test(\"status\", () => expect(res.getStatus()).to.equal(200));".into();
        self.asserts = "res.status: eq 200".into();
        if let ResponseState::Done(d) = &mut self.response {
            d.checks = vec![
                asserts::Outcome {
                    line: "res.status: eq 200".into(),
                    pass: true,
                    detail: String::new(),
                },
                asserts::Outcome {
                    line: format!("{}status", asserts::TEST_PREFIX),
                    pass: false,
                    detail: "expected 500 to equal 200".into(),
                },
            ];
        }
        self.focused = Pane::Request;
        self.request_tab = REQUEST_TABS.iter().position(|t| *t == tab).unwrap_or(0);
    }

    /// A sample profile whose `JWT` preset resolves (the `PWD` one
    /// misses keys), the request on preset `JWT`, and the request pane on
    /// `Auth` (OAuth 2.0, the Preset token row selected) or `Headers`
    /// (the virtual `Authorization` row selected). For kludge-core's
    /// glyph guard; nothing is sent.
    #[doc(hidden)]
    pub fn show_preset_sample(&mut self, tab: &str) {
        let var = |k: &str, v: &str| EnvVar {
            key: k.into(),
            value: v.into(),
            secret: false,
            placeholder: false,
        };
        self.envs = vec![Env {
            name: "sample".into(),
            http: vec![
                var("JWT_OAUTH_HOST", "auth.example.test"),
                var("JWT_OAUTH_CLIENT_ID", "sample-client"),
                var("JWT_OAUTH_CLIENT_SECRET", "sample-secret"),
                var("PWD_OAUTH_CLIENT_ID", "sample-client-2"),
            ],
            env: Vec::new(),
            cookies: Vec::new(),
        }];
        self.active_env = Some(0);
        self.env_active = "sample".into();
        self.auth.kind = AuthKind::OAuth2;
        self.auth.preset = "JWT".into();
        self.auth_cursor = 1;
        self.preset_row_focus = true;
        self.headers_cursor = 0;
        self.focused = Pane::Request;
        self.request_tab = REQUEST_TABS.iter().position(|t| *t == tab).unwrap_or(0);
    }

    /// A streamed response with `chunks` arrived so far (nothing sent).
    /// For kludge-core's glyph guard.
    #[doc(hidden)]
    pub fn show_stream(&mut self, headers: Vec<(String, String)>, chunks: &[&str]) {
        self.stream_head(200, "OK".into(), headers, Instant::now());
        for c in chunks {
            self.stream_chunk(c);
        }
    }

    /// A finished run of the active collection's requests with `states`
    /// (`p` pass, `f` a failed check, `e` an error), nothing sent. For
    /// kludge-core's glyph guard.
    #[doc(hidden)]
    pub fn show_run_sample(&mut self, states: &str) {
        let Some(c) = self.collections.first() else {
            return;
        };
        let mut rows = Vec::new();
        for (r, st) in c.requests.iter().zip(states.chars()) {
            let (state, status, error, checks) = match st {
                'p' => (
                    runner::RowState::Pass,
                    Some(200),
                    None,
                    vec![asserts::Outcome {
                        line: "status == 200".into(),
                        pass: true,
                        detail: String::new(),
                    }],
                ),
                'f' => (
                    runner::RowState::Fail,
                    Some(500),
                    None,
                    vec![asserts::Outcome {
                        line: "status == 200".into(),
                        pass: false,
                        detail: "got 500".into(),
                    }],
                ),
                _ => (
                    runner::RowState::Error,
                    None,
                    Some("request: connection refused".to_string()),
                    Vec::new(),
                ),
            };
            rows.push(runner::RunRow {
                iteration: 1,
                name: r.name.clone(),
                method: r.method.clone(),
                key: (c.name.clone(), r.folder.clone(), r.name.clone()),
                state,
                status,
                ms: 42,
                checks,
                error,
            });
        }
        self.runner.show_sample(c.name.clone(), rows);
    }

    /// A pass-2 screen for kludge-core's glyph guard (nothing sent or
    /// stored): `cookies`, `cookie-form`, `history`, `diff-picker`,
    /// `codegen`, `run-options`, `export-picker`, `send-auth`,
    /// `send-auth-token`, `auth-sigv4`,
    /// `auth-ntlm`, `settings-tls`.
    #[doc(hidden)]
    pub fn show_pass2_sample(&mut self, which: &str) {
        self.popup = None;
        self.history_open = false;
        match which {
            "cookies" | "cookie-form" => {
                if let Some(env) = self.active_env.and_then(|i| self.envs.get_mut(i)) {
                    env.cookies = vec![
                        StoredCookie {
                            name: "sid".into(),
                            value: "sample-cookie-secret".into(),
                            domain: "api.example.invalid".into(),
                            path: "/".into(),
                            secure: true,
                            http_only: true,
                            expires_at: Some(4_102_444_800),
                        },
                        StoredCookie {
                            name: "theme".into(),
                            value: "dark".into(),
                            domain: ".example.invalid".into(),
                            path: "/".into(),
                            ..StoredCookie::default()
                        },
                    ];
                }
                self.focus_cookies();
                self.cookie_view.cursor = 0;
                if which == "cookie-form" {
                    self.cookies_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
                }
            }
            "history" => {
                let now = now_micros();
                self.history_cache = (0..4)
                    .map(|i| history::HistoryEntry {
                        ts: now - i * 60_000_000,
                        method: if i % 2 == 0 { "GET" } else { "POST" }.into(),
                        url: format!("https://api.example.invalid/items/{i}"),
                        status: if i == 3 { 500 } else { 200 },
                        elapsed_ms: 40 + i as u128,
                        size_bytes: 1200,
                        request_name: Some("guard/ping".into()),
                        collection: Some("guard".into()),
                        ..history::HistoryEntry::default()
                    })
                    .collect();
                self.hist = history::HistState {
                    hay: self.history_cache.iter().map(history::hay_of).collect(),
                    query: Some("get".into()),
                    coll: Some("guard".into()),
                    ..history::HistState::default()
                };
                self.history_open = true;
                self.history_cursor = 0;
                self.refilter_history();
            }
            "diff-picker" => {
                let src = |label: &str| resp_tools::DiffSource {
                    label: label.into(),
                    headers: Vec::new(),
                    body: Some("{}".into()),
                    ts: None,
                };
                self.popup = Some(popup::Popup::pick(
                    "diff the response against",
                    vec![
                        "history  2m ago  200  1.2 KB".into(),
                        "example  ok  200".into(),
                    ],
                    popup::PickKind::Diff(vec![src("history"), src("example")]),
                ));
            }
            "codegen" => {
                self.popup = Some(popup::Popup::pick(
                    "copy the request as code",
                    codegen::picker_rows(),
                    popup::PickKind::Codegen,
                ));
            }
            "run-options" => self.ask_run_options(TreeTarget::Collection(0)),
            "send-auth" | "send-auth-token" => {
                self.focused = Pane::Url;
                self.open_send_auth_picker();
                if which == "send-auth-token" {
                    for code in [KeyCode::Char('G'), KeyCode::Enter] {
                        self.popup_key(KeyEvent::new(code, KeyModifiers::NONE));
                    }
                    for c in "sample-secret-token".chars() {
                        self.popup_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
                    }
                }
            }
            "export-picker" => {
                self.popup = Some(popup::Popup::pick(
                    "export guard as",
                    export::Format::ALL.iter().map(|f| f.label().to_string()).collect(),
                    popup::PickKind::Export(0),
                ));
            }
            "auth-sigv4" | "auth-ntlm" => {
                self.focused = Pane::Request;
                self.request_tab = REQUEST_TABS.iter().position(|x| *x == "Auth").unwrap_or(0);
                self.auth = Auth {
                    kind: if which == "auth-ntlm" {
                        AuthKind::Ntlm
                    } else {
                        AuthKind::AwsV4
                    },
                    basic_username: "ada".into(),
                    basic_password: "sample-secret".into(),
                    ntlm_domain: "CORP".into(),
                    aws_access_key_id: "AKIDEXAMPLE".into(),
                    aws_secret_access_key: "sample-secret".into(),
                    aws_region: "eu-west-1".into(),
                    aws_service: "execute-api".into(),
                    ..Auth::default()
                };
                self.auth_cursor = 0;
            }
            "settings-tls" => {
                self.focused = Pane::Request;
                self.request_tab = REQUEST_TABS.iter().position(|x| *x == "Settings").unwrap_or(0);
                if let Some(env) = self.active_env.and_then(|i| self.envs.get_mut(i)) {
                    for (k, v) in [("_client_cert", "certs/client.pem"), ("_ca_cert", "certs/ca.pem")] {
                        env.http.retain(|x| x.key != k);
                        env.http.push(EnvVar::new(k, v));
                    }
                }
            }
            _ => {}
        }
    }

    /// The response diffed against an example body `old` (laid out here,
    /// not on a worker). For kludge-core's glyph guard.
    #[doc(hidden)]
    pub fn show_diff_sample(&mut self, old: &str) {
        let Some(new) = self.base_doc() else { return };
        let old =
            response::RespDoc::build(old, &[("content-type".into(), "application/json".into())]);
        let d = resp_tools::diff_docs(
            &old.text,
            &new.text,
            "example sample (status 200)",
            "current (status 200)",
        );
        self.resp_view.diff = Some(resp_tools::DiffView::ready("sample", d));
        self.focused = Pane::Response;
    }

    fn flat_rows(&self) -> Vec<SidebarRow> {
        self.tree_rows()
    }

    fn cursor_row(&self) -> Option<SidebarRow> {
        self.flat_rows().get(self.sidebar_cursor).copied()
    }

    /// `]` / `[`: sidebar -> request -> response, wrapping. The URL bar
    /// is the top of the request area (`k` at the top of the request
    /// pane goes up to it, `j` comes back down).
    fn cycle_focus(&mut self, forward: bool) {
        self.focused = match (self.focused, forward) {
            (Pane::Sidebar, true) => Pane::Request,
            (Pane::Url | Pane::Request, true) => Pane::Response,
            (Pane::Response, true) => Pane::Sidebar,
            (Pane::Sidebar, false) => Pane::Response,
            (Pane::Response, false) => Pane::Request,
            (Pane::Url | Pane::Request, false) => Pane::Sidebar,
        };
        self.edit_target = None;
    }

    /// `h` / `l` / `Left` / `Right` in the request pane: the previous /
    /// next sub-tab, wrapping (the column cursor starts on the key).
    fn step_request_tab(&mut self, forward: bool) {
        let n = REQUEST_TABS.len();
        self.request_tab = if forward {
            (self.request_tab + 1) % n
        } else {
            (self.request_tab + n - 1) % n
        };
        self.kv_col = KvColumn::Key;
    }

    fn set_status(&mut self, msg: String, kind: StatusKind) {
        self.status = Some((msg, kind));
    }

    /// Re-read every collection row (refs to open requests re-pointed
    /// by name, so a re-sort keeps them).
    fn refresh_collections(&mut self) {
        let cols = load_collections(&*self.kv);
        self.adopt_collections(cols);
    }

    /// Ask for a fresh copy of every profile, read on its own thread and
    /// merged by `poll` (`merge_envs`). One load at a time; a request
    /// while one is in flight runs after it.
    fn refresh_envs(&mut self) {
        if self.env_rx.is_some() {
            self.env_reload_wanted = true;
            return;
        }
        self.env_reload_wanted = false;
        self.env_gen = kludge_storage::env_generation();
        let (tx, rx) = mpsc::channel();
        let store = self.env_store.clone();
        let tag = self.env_writes;
        let started = std::thread::Builder::new()
            .name("kludge-http-env".into())
            .spawn(move || {
                let _ = tx.send((tag, store.load_all()));
            });
        match started {
            Ok(_) => self.env_rx = Some(rx),
            Err(e) => self.set_status(format!("profile load: {e}"), StatusKind::Error),
        }
    }

    /// Merge a finished load (from `poll`). A load older than this tab's
    /// last write is dropped and asked for again. Returns whether
    /// anything changed.
    fn merge_envs(&mut self) -> bool {
        let Some(rx) = &self.env_rx else {
            return false;
        };
        let (tag, result) = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.env_rx = None;
                return false;
            }
        };
        self.env_rx = None;
        if tag != self.env_writes {
            self.env_reload_wanted = true;
            return false;
        }
        match result {
            Ok(profiles) => {
                self.envs = profiles.into_iter().map(Env::from_profile).collect();
                self.resolve_active_env();
                self.sync_prof_grid();
            }
            Err(e) => self.set_status(format!("profile load: {e}"), StatusKind::Error),
        }
        true
    }

    /// This state's "Here" title and where its rows come from.
    fn here(&self) -> (&'static str, HttpHere) {
        if let Some(p) = &self.popup {
            if matches!(p, popup::Popup::Entries(_)) {
                return (
                    p.here_title(),
                    HttpHere::Table(entries_picker::HTTP_ENTRIES_HERE),
                );
            }
            if matches!(p, popup::Popup::CurlImport(_)) {
                return (
                    p.here_title(),
                    HttpHere::Table(curl_import_form::CURL_IMPORT_HERE),
                );
            }
            return (p.here_title(), HttpHere::State);
        }
        if self.history_open {
            return ("Here: history", HttpHere::Table(HTTP_HISTORY_HERE));
        }
        if self.prof_raw.is_some() {
            return ("Here: profile raw .env", HttpHere::Table(HTTP_RAW_HERE));
        }
        if self.runner.view.is_some() {
            return ("Here: runner results", HttpHere::Table(HTTP_RUNNER_HERE));
        }
        if self.prompt.is_some() {
            return ("Here: prompt", HttpHere::State);
        }
        if self.providers_typing() {
            return ("Here: providers filter", HttpHere::State);
        }
        if self.body_edit.is_some() {
            return ("Here: body editor", HttpHere::Table(HTTP_BODY_EDIT_HERE));
        }
        if self.resp_view.input.is_some() {
            return ("Here: response search", HttpHere::State);
        }
        if self.edit_target.is_some() {
            return ("Here: editing a field", HttpHere::State);
        }
        match self.focused {
            Pane::Sidebar if self.side_view == profiles::SideView::Cookies => {
                ("Here: Cookies", HttpHere::Table(HTTP_COOKIES_HERE))
            }
            Pane::Response if self.resp_view.diff.is_some() => {
                ("Here: response diff", HttpHere::Table(HTTP_DIFF_HERE))
            }
            Pane::Sidebar if self.side_view == profiles::SideView::Profiles => {
                match self.prof_focus {
                    profiles::ProfFocus::List => (
                        "Here: Profiles list",
                        HttpHere::Table(HTTP_PROFILES_LIST_HERE),
                    ),
                    profiles::ProfFocus::Grid => (
                        "Here: Profiles grid",
                        HttpHere::Table(HTTP_PROFILES_GRID_HERE),
                    ),
                }
            }
            Pane::Sidebar if self.providers.cursor.is_some() => (
                "Here: providers",
                HttpHere::Table(providers::HTTP_PROVIDERS_HERE),
            ),
            Pane::Sidebar if self.coll_vars_focused() => ("Here: collection vars", HttpHere::Pane),
            Pane::Sidebar => ("Here: Collections tree", HttpHere::Table(HTTP_TREE_HERE)),
            Pane::Url => ("Here: URL bar", HttpHere::Pane),
            Pane::Request => (REQUEST_PANE_HERE, HttpHere::Pane),
            Pane::Response => ("Here: response", HttpHere::Table(HTTP_RESPONSE_HERE)),
        }
    }

    /// `hints` with the area's own keys first, the globals after.
    fn pane_hints_first(&self) -> Vec<(&'static str, &'static str)> {
        let all = self.hints();
        let n = HTTP_GLOBAL_HINTS.len().min(all.len());
        let mut v = all[n..].to_vec();
        v.extend_from_slice(&all[..n]);
        v
    }

    fn resolve_active_env(&mut self) {
        self.active_env = self.envs.iter().position(|e| e.name == self.env_active);
        self.prof_cursor = self.prof_cursor.min(self.envs.len().saturating_sub(1));
    }

    fn save_collection(&mut self, idx: usize) -> Result<(), String> {
        let c = &self.collections[idx];
        let bytes = serde_json::to_vec(c).map_err(|e| e.to_string())?;
        self.kv
            .put(TREE_COLLECTIONS, c.name.as_bytes(), &bytes)
            .map_err(|e| e.to_string())?;
        let _ = self.kv.flush();
        self.note_own_write();
        Ok(())
    }

    /// Write profile `idx` back to the env store (both parts and cookies;
    /// the store keeps history when the vars changed).
    fn save_env(&mut self, idx: usize) -> Result<(), String> {
        let p = self.envs[idx].to_profile();
        self.env_writes += 1;
        self.env_store.save(&p)
    }

    /// [`HttpTab::save_env`] for a person's edit (the Profiles grid's `w`,
    /// raw mode): the keys it creates are added, empty, to the other
    /// profiles (`EnvStore::save_edit`); returns those profiles. The
    /// tab's copies of them follow on the next poll (the generation moved).
    fn save_env_edit(&mut self, idx: usize) -> Result<Vec<String>, String> {
        let p = self.envs[idx].to_profile();
        self.env_writes += 1;
        self.env_store.save_edit(&p)
    }

    /// Write only the cookie jar of profile `idx` (no history entry).
    fn save_env_cookies(&mut self, idx: usize) -> Result<(), String> {
        let e = &self.envs[idx];
        let (name, cookies) = (e.name.clone(), e.cookie_values());
        self.env_writes += 1;
        self.env_store.set_cookies(&name, cookies)
    }

    /// Keys of the active profile's secret vars (either part), for masking.
    fn active_secret_keys(&self) -> std::collections::HashSet<String> {
        self.active_env
            .and_then(|i| self.envs.get(i))
            .map(|e| {
                e.all_vars()
                    .filter(|p| p.secret)
                    .map(|p| p.key.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn save_active_env(&mut self) {
        let Some(i) = self.active_env else { return };
        if let Err(e) = self.save_env(i) {
            self.set_status(format!("profile save failed: {e}"), StatusKind::Error);
        }
    }

    fn cursor_collection(&self) -> Option<usize> {
        match self.cursor_row()? {
            SidebarRow::Collection { col } => Some(col),
            SidebarRow::Folder { col, .. } => Some(col),
            SidebarRow::Request { col, .. } => Some(col),
        }
    }

    fn select_collection(&mut self, name: &str) {
        let rows = self.flat_rows();
        for (i, r) in rows.iter().enumerate() {
            if let SidebarRow::Collection { col } = r
                && self.collections[*col].name == name
            {
                self.sidebar_cursor = i;
                return;
            }
        }
    }

    /// Sidebar `Enter` / `l` / `o`: a collection or folder folds; a
    /// request opens in its request tab (`tabs::open_request_tab`).
    fn open_selected(&mut self) {
        match self.cursor_row() {
            Some(SidebarRow::Request { col, req }) => self.open_request_tab(col, req),
            Some(_) => self.load_selected(),
            None => {}
        }
    }

    /// Fold the collection / folder under the cursor, or load the request
    /// under it into the active tab.
    fn load_selected(&mut self) {
        let Some(row) = self.cursor_row() else {
            return;
        };
        match row {
            SidebarRow::Collection { col } => {
                self.expanded[col] = !self.expanded[col];
                let total = self.flat_rows().len();
                if self.sidebar_cursor >= total {
                    self.sidebar_cursor = total.saturating_sub(1);
                }
            }
            SidebarRow::Folder { col, folder } => {
                self.toggle_folder(col, folder);
                let total = self.flat_rows().len();
                if self.sidebar_cursor >= total {
                    self.sidebar_cursor = total.saturating_sub(1);
                }
            }
            SidebarRow::Request { col, req } => self.load_request(col, req),
        }
    }

    /// Load request `(col, req)` into the active tab's live fields.
    fn load_request(&mut self, col: usize, req: usize) {
        let Some(r) = self
            .collections
            .get(col)
            .and_then(|c| c.requests.get(req))
            .cloned()
        else {
            return;
        };
        fill_from_request!(self, &r);
        self.headers_cursor = 0;
        self.params_cursor = 0;
        self.form_cursor = 0;
        self.auth_cursor = 0;
        self.current = Some(SidebarRef::Request { col, req });
        self.dirty = false;
        self.elsewhere = false;
        let label = format!("{}/{}", self.collections[col].name, r.name);
        self.set_status(format!("loaded: {label}"), StatusKind::Info);
        self.fill_preset_memo();
    }

    fn save_current(&mut self) {
        let Some(SidebarRef::Request { col, req }) = self.current else {
            self.set_status(
                "no current request - focus sidebar and press 'a'".into(),
                StatusKind::Info,
            );
            return;
        };
        {
            let r = &mut self.collections[col].requests[req];
            r.method = METHODS[self.method_idx].to_string();
            r.url = self.url.clone();
            r.headers = self.headers.clone();
            r.params = self.params.clone();
            r.body = self.body.clone();
            r.body_kind = self.body_kind;
            r.body_content_type = self.body_content_type.clone();
            r.body_form = self.body_form.clone();
            r.body_multipart = self.body_multipart.clone();
            r.body_variables = self.body_variables.clone();
            r.auth = self.auth.clone();
            r.timeout_ms = self.timeout_ms;
            r.follow_redirects = self.follow_redirects;
            r.max_redirects = self.max_redirects;
            r.pre_script = self.pre_script.clone();
            r.post_script = self.post_script.clone();
            r.pre_lang = self.pre_lang;
            r.post_lang = self.post_lang;
            r.asserts = self.asserts.clone();
            r.tests = self.tests.clone();
            r.notes = self.notes.clone();
            r.vars_pre = self.vars_pre.clone();
            r.vars_post = self.vars_post.clone();
        }
        match self.save_collection(col) {
            Ok(()) => {
                self.dirty = false;
                self.elsewhere = false;
                // Every other session reloads the row and a clean tab of
                // theirs follows (`follow_store`); say so, it is not obvious.
                self.set_status("saved - every window has it now".into(), StatusKind::Info);
            }
            Err(e) => self.set_status(format!("save failed: {e}"), StatusKind::Error),
        }
    }

    fn start_new_request(&mut self) {
        if self.collections.is_empty() {
            self.set_status(
                "no collection - press 'A' to create one first".into(),
                StatusKind::Info,
            );
            return;
        }
        self.prompt = Some(Prompt::NewRequest(String::new()));
    }

    fn start_new_collection(&mut self) {
        self.prompt = Some(Prompt::NewCollection(String::new()));
    }

    fn start_new_env(&mut self) {
        self.prompt = Some(Prompt::NewEnv(String::new()));
    }

    /// Push a slice of the current URL onto the system clipboard.
    /// Surfaces both success ("yanked host · api.example.com") and
    /// failure ("yank host: clipboard error: …") via the normal
    /// status-line channel. Empty slices (e.g. `Y q` on a query-less
    /// URL) report so the user knows nothing was written.
    fn copy_url_part(&mut self, part: UrlPart) {
        if self.url.is_empty() {
            self.set_status(
                format!("yank {}: URL is empty", part.label()),
                StatusKind::Error,
            );
            return;
        }
        let parts = split_url_parts(&self.url);
        let text = match part {
            UrlPart::Full => self.url.clone(),
            UrlPart::Host => parts.host,
            UrlPart::Path => parts.path,
            UrlPart::Query => parts.query,
        };
        if text.is_empty() {
            self.set_status(
                format!("yank {}: nothing to copy (URL has no {})", part.label(), part.label()),
                StatusKind::Info,
            );
            return;
        }
        let result = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(&text));
        match result {
            Ok(()) => self.set_status(
                format!("yanked {} | {}", part.label(), shorten_for_status(&text)),
                StatusKind::Info,
            ),
            Err(e) => self.set_status(
                format!("yank {}: clipboard error: {e}", part.label()),
                StatusKind::Error,
            ),
        }
    }

    /// `I` outside the Collections tree: the curl import form over the
    /// clipboard's curl (a flow when it matches a saved request). Pasting
    /// a curl into the URL field still fills the open request.
    fn import_curl_from_clipboard(&mut self) {
        let clip = match self.clip.get() {
            Ok(s) => s,
            Err(e) => {
                self.set_status(format!("clipboard read failed: {e}"), StatusKind::Error);
                return;
            }
        };
        let trimmed = clip.trim();
        if trimmed.is_empty() {
            self.set_status("clipboard is empty".into(), StatusKind::Error);
            return;
        }
        if !import::is_curl_command(trimmed) {
            self.set_status(
                "the clipboard holds no curl command (a curl pasted into the URL field fills this request)"
                    .into(),
                StatusKind::Error,
            );
            return;
        }
        let fallback = match self.current {
            Some(SidebarRef::Request { col, .. }) => {
                self.collections.get(col).map(|c| c.name.clone())
            }
            _ => None,
        };
        self.open_curl_import(trimmed, fallback);
    }

    /// The name of the collection under the sidebar's cursor.
    fn cursor_collection_name(&self) -> Option<String> {
        self.cursor_collection()
            .and_then(|i| self.collections.get(i))
            .map(|c| c.name.clone())
    }

    fn submit_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        match prompt {
            Prompt::NewCollection(input) => {
                let name = input.trim().to_string();
                if name.is_empty() {
                    return;
                }
                if self
                    .collections
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case(&name))
                {
                    self.set_status(format!("exists: {name}"), StatusKind::Error);
                    return;
                }
                let c = Collection {
                    name: name.clone(),
                    ..Collection::default()
                };
                self.collections.push(c);
                self.expanded.push(true);
                let idx = self.collections.len() - 1;
                if let Err(e) = self.save_collection(idx) {
                    self.set_status(format!("save failed: {e}"), StatusKind::Error);
                    self.collections.pop();
                    self.expanded.pop();
                    return;
                }
                self.refresh_collections();
                self.select_collection(&name);
                self.set_status(format!("collection: {name}"), StatusKind::Info);
            }
            Prompt::NewRequest(input) => {
                let name = input.trim().to_string();
                if name.is_empty() {
                    return;
                }
                let Some(col) = self.cursor_collection() else {
                    self.set_status(
                        "no collection at cursor".into(),
                        StatusKind::Error,
                    );
                    return;
                };
                let folder = match self.cursor_row() {
                    Some(SidebarRow::Folder { col, folder }) => {
                        self.collections[col].folders[folder].clone()
                    }
                    Some(SidebarRow::Request { col, req }) => {
                        self.collections[col].requests[req].folder.clone()
                    }
                    _ => String::new(),
                };
                if self.collections[col]
                    .requests
                    .iter()
                    .any(|r| r.folder == folder && r.name.eq_ignore_ascii_case(&name))
                {
                    self.set_status(format!("exists: {name}"), StatusKind::Error);
                    return;
                }
                let req = SavedRequest {
                    name: name.clone(),
                    method: METHODS[self.method_idx].to_string(),
                    url: self.url.clone(),
                    pre_script: self.pre_script.clone(),
                    post_script: self.post_script.clone(),
                    pre_lang: self.pre_lang,
                    post_lang: self.post_lang,
                    headers: self.headers.clone(),
                    params: self.params.clone(),
                    body: self.body.clone(),
                    body_kind: self.body_kind,
                    body_content_type: self.body_content_type.clone(),
                    body_form: self.body_form.clone(),
                    body_multipart: self.body_multipart.clone(),
                    auth: self.auth.clone(),
                    timeout_ms: self.timeout_ms,
                    follow_redirects: self.follow_redirects,
                    max_redirects: self.max_redirects,
                    body_variables: self.body_variables.clone(),
                    asserts: self.asserts.clone(),
                    tests: self.tests.clone(),
                    notes: self.notes.clone(),
                    vars_pre: self.vars_pre.clone(),
                    vars_post: self.vars_post.clone(),
                    folder,
                    ..SavedRequest::default()
                };
                self.collections[col].requests.push(req);
                let req_idx = self.collections[col].requests.len() - 1;
                if let Err(e) = self.save_collection(col) {
                    self.set_status(format!("save failed: {e}"), StatusKind::Error);
                    self.collections[col].requests.pop();
                    return;
                }
                self.expanded[col] = true;
                self.current = Some(SidebarRef::Request { col, req: req_idx });
                self.dirty = false;
                self.elsewhere = false;
                let col_name = self.collections[col].name.clone();
                self.select_req(col, req_idx);
                self.set_status(format!("saved: {col_name}/{name}"), StatusKind::Info);
            }
            Prompt::NewEnv(input) => {
                let name = input.trim().to_string();
                if name.is_empty() {
                    return;
                }
                if !kludge_storage::is_valid_profile_name(&name) {
                    self.set_status(
                        format!("bad profile name `{name}` (letters, digits, - _ . only)"),
                        StatusKind::Error,
                    );
                    return;
                }
                if self
                    .envs
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case(&name))
                {
                    self.set_status(format!("exists: {name}"), StatusKind::Error);
                    return;
                }
                self.envs.push(Env {
                    name: name.clone(),
                    ..Env::default()
                });
                let idx = self.envs.len() - 1;
                if let Err(e) = self.save_env(idx) {
                    self.set_status(format!("save failed: {e}"), StatusKind::Error);
                    self.envs.pop();
                    return;
                }
                self.prof_cursor = idx;
                self.sync_prof_grid();
                // Active for this session: the shell stores it and calls
                // `profile_changed` back.
                self.pending = Some(TabAction::SetProfile(name.clone()));
                self.set_status(format!("profile:{name} (new)"), StatusKind::Info);
            }
            Prompt::TreeDelete(t) => self.tree_delete(t),
            Prompt::CloseTab => self.close_tab_now(),
            Prompt::Run(t) => self.start_run(t),
            Prompt::ClearJar => self.clear_jar(),
            Prompt::ProviderDelete(name) => self.delete_provider_entry(&name),
        }
    }

    fn handle_key(&mut self, event: &Event) {
        // `[http] tree_start = "remember"`: a key that changed the folds
        // writes the collections it changed.
        if self.tree.start == kludge_config::TreeStart::Remember {
            let before = self.fold_snapshot();
            self.handle_key_inner(event);
            self.save_changed_folds(&before);
        } else {
            self.handle_key_inner(event);
        }
    }

    fn handle_key_inner(&mut self, event: &Event) {
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }

        if self.prompt.is_some() {
            self.handle_prompt_key(key.code);
            return;
        }

        if self.providers_typing() {
            self.providers_query_key(key.code);
            return;
        }

        if self.popup.is_some() {
            self.popup_key(*key);
            return;
        }

        if self.tree.captures() {
            self.tree_popup_key(*key);
            return;
        }

        if self.prof_raw.is_some() {
            self.prof_raw_key(event);
            return;
        }

        if self.body_edit.is_some() {
            self.body_edit_event(event);
            return;
        }

        if self.resp_form.is_some() {
            self.resp_form_key(*key);
            return;
        }

        if self.runner.view.is_some() {
            self.run_view_key(key.code);
            return;
        }

        if let Some(target) = self.edit_target {
            self.handle_edit_key(target, key.code);
            return;
        }

        if self.history_open {
            self.handle_history_key(key.code);
            return;
        }

        // A `/` query or a `.` filter being typed owns the keys.
        if self.resp_view.input.is_some() || self.resp_view.filter_input.is_some() {
            self.resp_key(*key);
            return;
        }

        // `g` is a prefix: `gt` / `gT` switch request tabs, `gg` (or `g`
        // then any other key) is the `g` the pane had (top), `Esc`
        // cancels. Not while a grid in the sidebar is mid-chord.
        let grid_busy = self.profiles_capture() || self.coll_vars_capture();
        // `z` in the Collections tree: `zR` / `zM` open / close all, `za`
        // folds the row; any other key cancels and is handled as usual.
        if self.tree.z_pending {
            self.tree.z_pending = false;
            if self.tree_z_key(key.code) {
                return;
            }
        } else if key.code == KeyCode::Char('z')
            && key.modifiers == KeyModifiers::NONE
            && self.focused == Pane::Sidebar
            && self.side_view == SideView::Collections
            && !self.coll_vars_focused()
            && !self.g_pending
        {
            self.tree.z_pending = true;
            return;
        }
        if self.g_pending {
            self.g_pending = false;
            match key.code {
                KeyCode::Char('t') => return self.cycle_tab(1),
                KeyCode::Char('T') => return self.cycle_tab(-1),
                KeyCode::Char('r') => return self.open_runs(),
                KeyCode::Esc => return,
                KeyCode::Char('g') => {
                    // The response body is a vim viewer: it reads `gg`
                    // as its own two keys.
                    if self.resp_viewer_focused() {
                        self.route_key(*key);
                    }
                    self.route_key(*key);
                    return;
                }
                _ => self.route_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE)),
            }
        } else if key.code == KeyCode::Char('g')
            && key.modifiers == KeyModifiers::NONE
            && !grid_busy
            && self.ws_session.as_ref().is_none_or(|s| !s.editing)
        {
            self.g_pending = true;
            return;
        }
        self.route_key(*key);
    }

    /// One key past the popups, editors and prefixes: the sidebar views,
    /// the tab's globals, then the focused pane.
    fn route_key(&mut self, key: KeyEvent) {
        // `Esc` stops a streamed body from any pane.
        if key.code == KeyCode::Esc && self.stop_stream() {
            return;
        }
        if self.dd_pending {
            self.dd_pending = false;
            if matches!(key.code, KeyCode::Char('d')) {
                if self.focused == Pane::Request {
                    self.delete_kv_row_in_focus();
                }
                return;
            }
        }

        // The response view (not WS) shadows the globals it rebinds:
        // `y` / `Y` copy the body, `s` saves it, `o` opens it.
        if self.focused == Pane::Response && self.ws_session.is_none() && self.resp_key(key) {
            return;
        }

        // `y`-prefix chord: copy a part of the current URL.
        if self.yank_pending {
            self.yank_pending = false;
            match key.code {
                KeyCode::Char('y') => {
                    self.copy_url_part(UrlPart::Full);
                    return;
                }
                KeyCode::Char('h') => {
                    self.copy_url_part(UrlPart::Host);
                    return;
                }
                KeyCode::Char('p') => {
                    self.copy_url_part(UrlPart::Path);
                    return;
                }
                KeyCode::Char('q') => {
                    self.copy_url_part(UrlPart::Query);
                    return;
                }
                KeyCode::Char('c') => {
                    self.copy_as_curl();
                    return;
                }
                KeyCode::Char('C') => {
                    self.start_codegen();
                    return;
                }
                _ => {} // fall through; non-yank key cancels the chord
            }
        }

        // The sidebar's Profiles view owns its keys first: its grid binds
        // `S`, `I`, `E`, `y`, `p`, `v`, ... which mean other things here.
        if self.focused == Pane::Sidebar
            && self.side_view == SideView::Profiles
            && self.profiles_key(key)
        {
            return;
        }
        // The Cookies view's keys (`d D X e n v`) shadow the globals.
        if self.focused == Pane::Sidebar
            && self.side_view == SideView::Cookies
            && self.cookies_key(key)
        {
            return;
        }
        // The Collections tree's keys (`c r m d n N J K y p I X R v w`)
        // shadow the globals of the same letter there.
        if self.focused == Pane::Sidebar
            && self.side_view == SideView::Collections
            && self.tree_key(key)
        {
            return;
        }

        match key.code {
            KeyCode::Char(']') => self.cycle_focus(true),
            KeyCode::Char('[') => self.cycle_focus(false),
            // Request tabs: `}` / `{` like `gt` / `gT`.
            KeyCode::Char('}') => self.cycle_tab(1),
            KeyCode::Char('{') => self.cycle_tab(-1),
            // Close the active request tab (asks when it has unsaved
            // edits). The last one resets to blank.
            KeyCode::Char('x') => self.close_tab_key(),
            KeyCode::Char('S') => self.save_current(),
            KeyCode::Char('s') => self.send_request(),
            // A one-shot "send with auth..." picker (nothing saved).
            KeyCode::Char('w') if matches!(self.focused, Pane::Url | Pane::Request) => {
                self.open_send_auth_picker()
            }
            // The request's entries (8.1): send / fill / save / delete.
            KeyCode::Char('n') if matches!(self.focused, Pane::Url | Pane::Request) => {
                self.open_entries_picker()
            }
            KeyCode::Char('A') => self.start_new_collection(),
            // In a GraphQL body `v` edits the variables (the global `v`
            // used to shadow it).
            KeyCode::Char('v') if !self.graphql_body_focused() => self.start_new_env(),
            // `E` from anywhere: the sidebar's Profiles view.
            KeyCode::Char('E') => self.focus_profiles(),
            KeyCode::Char('I') => self.import_curl_from_clipboard(),
            KeyCode::Char('\'') => self.open_history(),
            // Copy current URL (or pieces of it). `Y` is a one-key
            // shortcut for the full URL; `y` waits for h/p/q/y to pick
            // a piece. Works from any focus so the user can yank from
            // wherever they are.
            KeyCode::Char('Y') => self.copy_url_part(UrlPart::Full),
            KeyCode::Char('y') => self.yank_pending = true,
            _ => match self.focused {
                Pane::Sidebar => self.handle_sidebar_key(key.code),
                Pane::Url => self.handle_url_normal_key(key.code),
                Pane::Request => self.handle_request_key(key.code),
                Pane::Response => self.handle_response_key(key.code),
            },
        }
    }

    fn handle_sidebar_key(&mut self, code: KeyCode) {
        let total = self.flat_rows().len();
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                if total > 0 {
                    self.sidebar_cursor = (self.sidebar_cursor + 1).min(total - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.sidebar_cursor = self.sidebar_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => self.sidebar_cursor = 0,
            KeyCode::Char('G') | KeyCode::End => {
                if total > 0 {
                    self.sidebar_cursor = total - 1;
                }
            }
            KeyCode::Char('a') => self.start_new_request(),
            KeyCode::Char('H') => self.cycle_side_view(false),
            KeyCode::Char('L') => self.cycle_side_view(true),
            // `Enter` / `l` / `Right` / `o`: fold a collection or folder;
            // open a request in its request tab (a new one unless it is
            // open or this one is blank). Only `]` / `[` leave the
            // sidebar.
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right | KeyCode::Char('o') => {
                self.open_selected()
            }
            // `h` / `Left`: fold an open collection / folder, else go to
            // the row's parent.
            KeyCode::Char('h') | KeyCode::Left => self.tree_left(),
            _ => {}
        }
    }

    fn handle_url_normal_key(&mut self, code: KeyCode) {
        match code {
            // `h` / `l` pick method / URL; the bar's ends are its edges.
            KeyCode::Char('h') | KeyCode::Left => self.url_field = UrlField::Method,
            KeyCode::Char('l') | KeyCode::Right => self.url_field = UrlField::Url,
            KeyCode::Char('j') | KeyCode::Down => self.focused = Pane::Request,
            // `m` / `Enter` on the method: next method (`Space` is the
            // leader in every tab).
            KeyCode::Char('m') => {
                self.method_idx = (self.method_idx + 1) % METHODS.len();
                self.dirty = true;
            }
            KeyCode::Enter if matches!(self.url_field, UrlField::Method) => {
                self.method_idx = (self.method_idx + 1) % METHODS.len();
                self.dirty = true;
            }
            KeyCode::Char('M') => {
                self.method_idx = (self.method_idx + METHODS.len() - 1) % METHODS.len();
                self.dirty = true;
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                if matches!(self.url_field, UrlField::Url) {
                    self.start_edit(EditTarget::Url);
                }
            }
            _ => {}
        }
    }

    fn graphql_body_focused(&self) -> bool {
        self.focused == Pane::Request
            && REQUEST_TABS[self.request_tab] == "Body"
            && self.body_kind == BodyKind::GraphQL
    }

    /// Whether the request pane's cursor is on the Auth tab's Preset
    /// token row (OAuth 2.0).
    fn on_auth_preset_row(&self) -> bool {
        if REQUEST_TABS[self.request_tab] != "Auth" || self.auth.kind != AuthKind::OAuth2 {
            return false;
        }
        let fields = oauth_visible_fields(self.auth.oauth.grant);
        fields
            .get(self.auth_cursor.min(fields.len().saturating_sub(1)))
            .is_some_and(|f| *f == OAuthField::Preset)
    }

    /// Whether `k` / `Up` in the request pane is at the top of what the
    /// sub-tab shows (so it goes up to the URL bar).
    fn request_at_top(&self) -> bool {
        match REQUEST_TABS[self.request_tab] {
            "Headers" => {
                self.headers_cursor == 0 && (self.preset_row_focus || !self.preset_row_visible())
            }
            "Params" => self.params_cursor == 0,
            "Body" => match self.body_kind {
                BodyKind::Form => self.form_cursor == 0,
                BodyKind::Multipart => self.multipart_cursor == 0,
                _ => true,
            },
            "Auth" => self.auth_cursor == 0,
            "Settings" => self.settings_cursor == 0,
            "Scripts" => self.script_field == ScriptField::Pre,
            _ => true,
        }
    }

    fn handle_request_key(&mut self, code: KeyCode) {
        // The Headers tab's virtual `Authorization` row (token presets).
        if REQUEST_TABS[self.request_tab] == "Headers" && self.handle_preset_row_key(code) {
            return;
        }
        // The Auth tab's Preset token row: `Left` / `Right` move the
        // choice (elsewhere they step the sub-tab).
        if matches!(code, KeyCode::Left | KeyCode::Right) && self.on_auth_preset_row() {
            self.cycle_preset(code == KeyCode::Right);
            return;
        }
        match code {
            KeyCode::Char('H') | KeyCode::BackTab | KeyCode::Char('h') => {
                self.step_request_tab(false)
            }
            KeyCode::Char('L') | KeyCode::Tab | KeyCode::Char('l') => self.step_request_tab(true),
            // A key / value table: `Left` / `Right` move between its key
            // and value columns, past either one the sub-tab. Elsewhere
            // they are `h` / `l`.
            KeyCode::Left | KeyCode::Right => {
                let right = code == KeyCode::Right;
                match (self.kv_table_in_focus().is_some(), self.kv_col, right) {
                    (true, KvColumn::Key, true) => self.kv_col = KvColumn::Value,
                    (true, KvColumn::Value, false) => self.kv_col = KvColumn::Key,
                    _ => self.step_request_tab(right),
                }
            }
            KeyCode::Char('k') | KeyCode::Up if self.request_at_top() => {
                self.focused = Pane::Url;
            }
            _ => match REQUEST_TABS[self.request_tab] {
                "Headers" => self.handle_kv_normal(KvWhich::Headers, code),
                "Params" => self.handle_kv_normal(KvWhich::Params, code),
                "Body" => self.handle_body_normal(code),
                "Auth" => self.handle_auth_normal(code),
                "Settings" => self.handle_settings_normal(code),
                "Scripts" => self.handle_scripts_normal_key(code),
                "Assert" => {
                    if matches!(code, KeyCode::Char('e') | KeyCode::Enter) {
                        self.start_edit(EditTarget::Asserts);
                    }
                }
                "Vars" => {
                    if matches!(code, KeyCode::Char('e') | KeyCode::Enter) {
                        self.start_edit(EditTarget::Vars);
                    }
                }
                "Docs" => {
                    if matches!(code, KeyCode::Char('e') | KeyCode::Enter) {
                        self.start_edit(EditTarget::Docs);
                    }
                }
                _ => {}
            },
        }
    }

    /// The key / value table the request pane shows, if any.
    fn kv_table_in_focus(&self) -> Option<KvWhich> {
        match REQUEST_TABS[self.request_tab] {
            "Headers" => Some(KvWhich::Headers),
            "Params" => Some(KvWhich::Params),
            "Body" if self.body_kind == BodyKind::Form => Some(KvWhich::Form),
            _ => None,
        }
    }

    fn kv_rows_len(&self, which: KvWhich) -> usize {
        match which {
            KvWhich::Headers => self.headers.len(),
            KvWhich::Params => self.params.len(),
            KvWhich::Form => self.body_form.len(),
        }
    }

    fn kv_cursor(&self, which: KvWhich) -> usize {
        match which {
            KvWhich::Headers => self.headers_cursor,
            KvWhich::Params => self.params_cursor,
            KvWhich::Form => self.form_cursor,
        }
    }

    fn set_kv_cursor(&mut self, which: KvWhich, c: usize) {
        match which {
            KvWhich::Headers => self.headers_cursor = c,
            KvWhich::Params => self.params_cursor = c,
            KvWhich::Form => self.form_cursor = c,
        }
    }

    fn active_collection_idx(&self) -> Option<usize> {
        match self.current {
            Some(SidebarRef::Request { col, .. }) => Some(col),
            Some(SidebarRef::Collection { col }) => Some(col),
            None => self.cursor_collection(),
        }
    }

    fn handle_kv_normal(&mut self, which: KvWhich, code: KeyCode) {
        let len = self.kv_rows_len(which);
        let cur = self.kv_cursor(which);
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                if len > 0 {
                    self.set_kv_cursor(which, (cur + 1).min(len - 1));
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.set_kv_cursor(which, cur.saturating_sub(1));
            }
            KeyCode::Char('g') | KeyCode::Home => self.set_kv_cursor(which, 0),
            KeyCode::Char('G') | KeyCode::End => {
                if len > 0 {
                    self.set_kv_cursor(which, len - 1);
                }
            }
            // `m`: the row's `[x]` (was `Space`; `t` is the body kind in a
            // Form body, so the checkbox is `m` in every table).
            KeyCode::Char('m') => {
                if len > 0 {
                    self.toggle_kv_enabled(which, cur);
                }
            }
            KeyCode::Char('a') => self.add_kv_row(which),
            KeyCode::Char('d') => self.dd_pending = true,
            KeyCode::Char('e') | KeyCode::Enter => {
                if len > 0 {
                    self.start_edit(EditTarget::KvCell {
                        which,
                        row: cur,
                        column: self.kv_col,
                    });
                }
            }
            _ => {}
        }
    }

    fn add_kv_row(&mut self, which: KvWhich) {
        match which {
            KvWhich::Headers => {
                self.headers.push(KvPair::new());
                self.headers_cursor = self.headers.len() - 1;
                self.start_edit(EditTarget::KvCell {
                    which,
                    row: self.headers_cursor,
                    column: KvColumn::Key,
                });
                self.dirty = true;
            }
            KvWhich::Params => {
                self.params.push(KvPair::new());
                self.params_cursor = self.params.len() - 1;
                self.start_edit(EditTarget::KvCell {
                    which,
                    row: self.params_cursor,
                    column: KvColumn::Key,
                });
                self.dirty = true;
            }
            KvWhich::Form => {
                self.body_form.push(KvPair::new());
                self.form_cursor = self.body_form.len() - 1;
                self.start_edit(EditTarget::KvCell {
                    which,
                    row: self.form_cursor,
                    column: KvColumn::Key,
                });
                self.dirty = true;
            }
        }
    }

    fn delete_kv_row_in_focus(&mut self) {
        if self.focused != Pane::Request {
            return;
        }
        if REQUEST_TABS[self.request_tab] == "Body" && self.body_kind == BodyKind::Multipart {
            if !self.body_multipart.is_empty() {
                let cur = self.multipart_cursor.min(self.body_multipart.len() - 1);
                self.body_multipart.remove(cur);
                if self.multipart_cursor >= self.body_multipart.len() {
                    self.multipart_cursor = self.body_multipart.len().saturating_sub(1);
                }
                self.dirty = true;
            }
            return;
        }
        let which = match REQUEST_TABS[self.request_tab] {
            "Headers" => KvWhich::Headers,
            "Params" => KvWhich::Params,
            "Body" if self.body_kind == BodyKind::Form => KvWhich::Form,
            _ => return,
        };
        let len = self.kv_rows_len(which);
        if len == 0 {
            return;
        }
        let cur = self.kv_cursor(which);
        match which {
            KvWhich::Headers => {
                self.headers.remove(cur);
                self.dirty = true;
                if self.headers_cursor >= self.headers.len() {
                    self.headers_cursor = self.headers.len().saturating_sub(1);
                }
            }
            KvWhich::Params => {
                self.params.remove(cur);
                self.dirty = true;
                if self.params_cursor >= self.params.len() {
                    self.params_cursor = self.params.len().saturating_sub(1);
                }
            }
            KvWhich::Form => {
                self.body_form.remove(cur);
                self.dirty = true;
                if self.form_cursor >= self.body_form.len() {
                    self.form_cursor = self.body_form.len().saturating_sub(1);
                }
            }
        }
    }

    fn toggle_kv_enabled(&mut self, which: KvWhich, row: usize) {
        match which {
            KvWhich::Headers => {
                if let Some(p) = self.headers.get_mut(row) {
                    p.enabled = !p.enabled;
                    self.dirty = true;
                }
            }
            KvWhich::Params => {
                if let Some(p) = self.params.get_mut(row) {
                    p.enabled = !p.enabled;
                    self.dirty = true;
                }
            }
            KvWhich::Form => {
                if let Some(p) = self.body_form.get_mut(row) {
                    p.enabled = !p.enabled;
                    self.dirty = true;
                }
            }
        }
    }

    fn handle_settings_normal(&mut self, code: KeyCode) {
        let total = 3usize; // timeout, follow_redirects, max_redirects
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.settings_cursor = (self.settings_cursor + 1).min(total - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.settings_cursor = self.settings_cursor.saturating_sub(1);
            }
            // `t` / `Enter` / `e` on Follow redirects: toggle it.
            KeyCode::Char('t') | KeyCode::Char('e') | KeyCode::Enter
                if self.settings_cursor == 1 =>
            {
                self.follow_redirects = !self.follow_redirects;
                self.dirty = true;
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                let target = match self.settings_cursor {
                    0 => EditTarget::SettingsTimeout,
                    2 => EditTarget::SettingsMaxRedirects,
                    _ => return,
                };
                self.start_edit(target);
            }
            _ => {}
        }
    }

    fn handle_body_normal(&mut self, code: KeyCode) {
        // `t` cycles body kind regardless of which kind we're in.
        if matches!(code, KeyCode::Char('t')) {
            self.body_kind = self.body_kind.next();
            self.dirty = true;
            return;
        }
        if matches!(code, KeyCode::Char('T')) {
            self.body_kind = self.body_kind.prev();
            self.dirty = true;
            return;
        }
        match self.body_kind {
            BodyKind::None => {}
            BodyKind::Raw => match code {
                KeyCode::Char('c') => {
                    self.start_edit(EditTarget::BodyContentType);
                }
                KeyCode::Char('e') | KeyCode::Enter => {
                    self.start_edit(EditTarget::Body);
                }
                _ => {}
            },
            BodyKind::Json => match code {
                KeyCode::Char('e') | KeyCode::Enter => {
                    self.start_edit(EditTarget::Body);
                }
                _ => {}
            },
            BodyKind::Form => self.handle_kv_normal(KvWhich::Form, code),
            BodyKind::Multipart => self.handle_multipart_normal(code),
            // GraphQL: `q` / Enter edits the query (top pane), `v`
            // edits the variables JSON (bottom pane). Mirrors how
            // Raw mode uses `c` for content-type + `e` for body.
            BodyKind::GraphQL => match code {
                KeyCode::Char('q') | KeyCode::Char('e') | KeyCode::Enter => {
                    self.start_edit(EditTarget::Body);
                }
                KeyCode::Char('v') => {
                    self.start_edit(EditTarget::BodyVariables);
                }
                _ => {}
            },
        }
    }

    fn handle_auth_normal(&mut self, code: KeyCode) {
        if matches!(code, KeyCode::Char('t')) {
            self.auth.kind = self.auth.kind.next();
            self.auth_cursor = 0;
            self.dirty = true;
            return;
        }
        if matches!(code, KeyCode::Char('T')) {
            self.auth.kind = self.auth.kind.prev();
            self.auth_cursor = 0;
            self.dirty = true;
            return;
        }
        if self.auth.kind == AuthKind::OAuth2 {
            self.handle_oauth_normal(code);
            return;
        }
        // A preset (the request's own, or inherited): `f` its token, `o`
        // clears - as on the OAuth 2.0 form.
        if self.live_preset().is_some() {
            match code {
                KeyCode::Char('f') => return self.fetch_preset_token(),
                KeyCode::Char('o') => return self.clear_request_tokens(),
                _ => {}
            }
        }
        let n_fields = match self.auth.kind {
            AuthKind::None | AuthKind::Inherit => 0,
            AuthKind::Bearer => 1,
            AuthKind::Basic => 2,
            AuthKind::ApiKey => 3,
            AuthKind::Digest => 2,
            AuthKind::Ntlm => 3,
            AuthKind::AwsV4 => AWS_FIELDS.len(),
            AuthKind::OAuth2 => unreachable!(),
        };
        if n_fields == 0 {
            return;
        }
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.auth_cursor = (self.auth_cursor + 1).min(n_fields - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.auth_cursor = self.auth_cursor.saturating_sub(1);
            }
            // `Enter` / `e` on the placement row: Header / Query (`t` is
            // the auth kind here).
            KeyCode::Char('e') | KeyCode::Enter
                if self.auth.kind == AuthKind::ApiKey && self.auth_cursor == 2 =>
            {
                self.auth.api_key_in = self.auth.api_key_in.toggled();
                self.dirty = true;
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                let target = match (self.auth.kind, self.auth_cursor) {
                    (AuthKind::Bearer, 0) => EditTarget::AuthBearer,
                    (AuthKind::Basic, 0) => EditTarget::AuthBasicUsername,
                    (AuthKind::Basic, 1) => EditTarget::AuthBasicPassword,
                    (AuthKind::ApiKey, 0) => EditTarget::AuthApiKeyName,
                    (AuthKind::ApiKey, 1) => EditTarget::AuthApiKeyValue,
                    (AuthKind::Digest | AuthKind::Ntlm, 0) => EditTarget::AuthBasicUsername,
                    (AuthKind::Digest | AuthKind::Ntlm, 1) => EditTarget::AuthBasicPassword,
                    (AuthKind::Ntlm, 2) => EditTarget::AuthExtra(AuthField::NtlmDomain),
                    (AuthKind::AwsV4, i) if i < AWS_FIELDS.len() => {
                        EditTarget::AuthExtra(AWS_FIELDS[i])
                    }
                    _ => return,
                };
                self.start_edit(target);
            }
            _ => {}
        }
    }

    fn handle_oauth_normal(&mut self, code: KeyCode) {
        let fields = oauth_visible_fields(self.auth.oauth.grant);
        let n = fields.len();
        if n == 0 {
            return;
        }
        let cur = self.auth_cursor.min(n - 1);
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.auth_cursor = (cur + 1).min(n - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.auth_cursor = cur.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                if matches!(fields[cur], OAuthField::Grant) {
                    // top-of-list jump
                    self.auth_cursor = 0;
                } else {
                    self.start_oauth_authorize();
                }
            }
            KeyCode::Char('G') => self.auth_cursor = n - 1,
            // `Enter` / `e` on a choice row: cycle the grant, the preset,
            // flip PKCE (`t` is the auth kind here).
            KeyCode::Char('e') | KeyCode::Enter
                if matches!(
                    fields[cur],
                    OAuthField::Grant | OAuthField::Pkce | OAuthField::Preset
                ) =>
            {
                match fields[cur] {
                    OAuthField::Grant => {
                        self.auth.oauth.grant = self.auth.oauth.grant.next();
                        self.auth_cursor = 0;
                        self.dirty = true;
                    }
                    OAuthField::Pkce => {
                        self.auth.oauth.pkce = !self.auth.oauth.pkce;
                        self.dirty = true;
                    }
                    _ => self.cycle_preset(true),
                }
            }
            // A preset's token, else the form's.
            KeyCode::Char('f') if !self.auth.preset.is_empty() => self.fetch_preset_token(),
            KeyCode::Char('f') => self.fetch_oauth_token(),
            KeyCode::Char('o') => self.clear_request_tokens(),
            KeyCode::Char('e') | KeyCode::Enter => {
                let f = fields[cur];
                let refresh_grant = f == OAuthField::RefreshToken
                    && self.auth.oauth.grant == OAuthGrant::RefreshToken;
                if f.is_editable_text() || refresh_grant {
                    self.start_edit(EditTarget::OAuth(f));
                }
            }
            _ => {}
        }
    }

    fn edit_oauth_field(&mut self, code: KeyCode) {
        let Some(EditTarget::OAuth(field)) = self.edit_target else {
            return;
        };
        let cursor = self.edit_cursor;
        let Some(buf) = self.oauth_field_buf_mut(field) else {
            self.edit_target = None;
            return;
        };
        let cursor = cursor.min(buf.len());
        let mut new_cursor = cursor;
        let mut mutated = false;
        match code {
            KeyCode::Esc | KeyCode::Enter => {
                self.edit_target = None;
                return;
            }
            KeyCode::Left => new_cursor = prev_char_boundary(buf, cursor),
            KeyCode::Right => new_cursor = next_char_boundary(buf, cursor),
            KeyCode::Home => new_cursor = 0,
            KeyCode::End => new_cursor = buf.len(),
            KeyCode::Backspace => {
                if cursor > 0 {
                    let prev = prev_char_boundary(buf, cursor);
                    buf.replace_range(prev..cursor, "");
                    new_cursor = prev;
                    mutated = true;
                }
            }
            KeyCode::Delete => {
                if cursor < buf.len() {
                    let next = next_char_boundary(buf, cursor);
                    buf.replace_range(cursor..next, "");
                    mutated = true;
                }
            }
            KeyCode::Char(c) => {
                let mut tmp = [0u8; 4];
                let s = c.encode_utf8(&mut tmp);
                buf.insert_str(cursor, s);
                new_cursor = cursor + s.len();
                mutated = true;
            }
            _ => {}
        }
        self.edit_cursor = new_cursor;
        if mutated {
            self.dirty = true;
            self.stamp_typed_token(field);
        }
    }

    /// A hand-typed access token belongs to the profile it was typed
    /// under: its `token_key` is the config's key now.
    fn stamp_typed_token(&mut self, f: OAuthField) {
        if f == OAuthField::AccessToken {
            let vars = self.merged_vars_map();
            self.auth.oauth.token_key = oauth::manual_cache_key(&self.auth.oauth, &vars);
        }
    }

    fn handle_scripts_normal_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.script_field = match self.script_field {
                    ScriptField::Pre => ScriptField::Post,
                    _ => ScriptField::Tests,
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.script_field = match self.script_field {
                    ScriptField::Tests => ScriptField::Post,
                    _ => ScriptField::Pre,
                }
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                self.start_edit(match self.script_field {
                    ScriptField::Pre => EditTarget::PreScript,
                    ScriptField::Post => EditTarget::PostScript,
                    ScriptField::Tests => EditTarget::TestsScript,
                });
            }
            KeyCode::Char('t') => {
                match self.script_field {
                    ScriptField::Pre => self.pre_lang = self.pre_lang.next(),
                    // Tests run in the post script's language.
                    ScriptField::Post | ScriptField::Tests => {
                        self.post_lang = self.post_lang.next()
                    }
                }
                self.dirty = true;
            }
            _ => {}
        }
    }

    /// The response pane's keys `resp_key` left: a WS session's
    /// transcript keys (only `]` / `[` leave the pane).
    fn handle_response_key(&mut self, code: KeyCode) {
        // WS sessions own the response pane completely. Bypass the
        // normal tab-cycling so `H` / `L` don't reach the
        // RESPONSE_TABS bar (it isn't drawn in WS mode).
        if self.ws_session.is_some() {
            self.handle_ws_response_key(code);
        }
    }

    /// Keyboard handling for the WS response pane. `i` enters the
    /// input bar; while editing, plain chars extend, Backspace
    /// truncates, Enter sends, Esc leaves input mode. Outside input
    /// mode, `x` closes the socket and dismisses the WS pane.
    fn handle_ws_response_key(&mut self, code: KeyCode) {
        let Some(session) = self.ws_session.as_mut() else { return };
        if session.editing {
            match code {
                KeyCode::Esc => session.editing = false,
                KeyCode::Enter => {
                    session.editing = false;
                    self.ws_send_input();
                }
                KeyCode::Backspace => {
                    session.input.pop();
                }
                KeyCode::Char(c) => session.input.push(c),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Char('i') => {
                if matches!(session.status, WsStatus::Open) {
                    session.editing = true;
                }
            }
            KeyCode::Char('x') | KeyCode::Esc => {
                // Drop the session — outbound sender goes away,
                // writer / reader exit on their own.
                self.ws_session = None;
            }
            _ => {}
        }
    }

    /// Begin editing `target`, parking the cursor at end-of-buffer.
    fn start_edit(&mut self, target: EditTarget) {
        // Multi-line fields open in the vim buffer, not the one-line editor.
        if matches!(
            target,
            EditTarget::Body
                | EditTarget::BodyVariables
                | EditTarget::PreScript
                | EditTarget::PostScript
                | EditTarget::Asserts
                | EditTarget::TestsScript
                | EditTarget::Vars
                | EditTarget::Docs
        ) {
            self.open_body_editor(target);
            return;
        }
        self.edit_target = Some(target);
        self.edit_cursor = self.edit_buf_len(target);
    }

    /// Text of the currently-edited field, or `None` when no field is
    /// being edited (or when the target stores something other than a
    /// `String` — e.g. the numeric settings cells). Mirrors
    /// `edit_buf_len` but returns the slice instead of just the length.
    /// Used by the `{{var}}` hover hint.
    fn current_edit_buf(&self) -> Option<&str> {
        let target = self.edit_target?;
        Some(match target {
            EditTarget::Url => self.url.as_str(),
            EditTarget::Body => self.body.as_str(),
            EditTarget::BodyContentType => self.body_content_type.as_str(),
            EditTarget::BodyVariables => self.body_variables.as_str(),
            EditTarget::PreScript => self.pre_script.as_str(),
            EditTarget::PostScript => self.post_script.as_str(),
            EditTarget::AuthBearer => self.auth.bearer_token.as_str(),
            EditTarget::AuthBasicUsername => self.auth.basic_username.as_str(),
            EditTarget::AuthBasicPassword => self.auth.basic_password.as_str(),
            EditTarget::AuthApiKeyName => self.auth.api_key_name.as_str(),
            EditTarget::AuthApiKeyValue => self.auth.api_key_value.as_str(),
            EditTarget::AuthExtra(f) => self.auth.field(f).as_str(),
            EditTarget::OAuth(f) => self.oauth_field_buf(f)?.as_str(),
            EditTarget::SettingsTimeout
            | EditTarget::SettingsMaxRedirects
            | EditTarget::Asserts
            | EditTarget::TestsScript
            | EditTarget::Vars
            | EditTarget::Docs
            | EditTarget::Inherited => return None,
            EditTarget::KvCell { which, row, column } => {
                self.kv_cell_buf(which, row, column)?.as_str()
            }
            EditTarget::MultipartCell { row, column } => {
                self.multipart_cell_buf(row, column)?.as_str()
            }
        })
    }

    /// If the edit cursor is currently inside a `{{varname}}` token,
    /// return `(name, lookup)` where `lookup` is `Some(value)` from the
    /// merged collection+env vars or `None` for an unset reference.
    /// The footer renders this as a hint so the user can see what
    /// `{{varname}}` will resolve to *before* hitting Send.
    fn current_var_hover(&self) -> Option<(String, Option<String>)> {
        let buf = self.current_edit_buf()?;
        let cursor = self.edit_cursor.min(buf.len());
        let name = var_at_cursor(buf, cursor)?;
        let mut value = self.merged_vars_map().get(&name).cloned();
        // A secret var's value is never drawn: the hint says it is set.
        let secret = self.active_secret_keys().contains(&name)
            || self
                .envs
                .iter()
                .find(|e| e.name == SHARED_PROFILE)
                .is_some_and(|e| e.all_vars().any(|p| p.secret && p.key == name));
        if secret && value.is_some() {
            value = Some(MASK.to_string());
        }
        // A long value (the providers' security context) is cut, never
        // drawn whole on the footer.
        let value = value.map(|v| crate::providers::cut(&v, 80));
        Some((name, value))
    }

    fn edit_buf_len(&self, target: EditTarget) -> usize {
        match target {
            EditTarget::Url => self.url.len(),
            EditTarget::Body => self.body.len(),
            EditTarget::BodyContentType => self.body_content_type.len(),
            EditTarget::BodyVariables => self.body_variables.len(),
            EditTarget::PreScript => self.pre_script.len(),
            EditTarget::PostScript => self.post_script.len(),
            EditTarget::AuthBearer => self.auth.bearer_token.len(),
            EditTarget::AuthBasicUsername => self.auth.basic_username.len(),
            EditTarget::AuthBasicPassword => self.auth.basic_password.len(),
            EditTarget::AuthApiKeyName => self.auth.api_key_name.len(),
            EditTarget::AuthApiKeyValue => self.auth.api_key_value.len(),
            EditTarget::AuthExtra(f) => self.auth.field(f).len(),
            EditTarget::OAuth(f) => self.oauth_field_buf(f).map(|s| s.len()).unwrap_or(0),
            EditTarget::SettingsTimeout
            | EditTarget::SettingsMaxRedirects
            | EditTarget::Asserts
            | EditTarget::TestsScript
            | EditTarget::Vars
            | EditTarget::Docs
            | EditTarget::Inherited => 0,
            EditTarget::KvCell { which, row, column } => self
                .kv_cell_buf(which, row, column)
                .map(|s| s.len())
                .unwrap_or(0),
            EditTarget::MultipartCell { row, column } => self
                .multipart_cell_buf(row, column)
                .map(|s| s.len())
                .unwrap_or(0),
        }
    }

    fn oauth_field_buf(&self, f: OAuthField) -> Option<&String> {
        let o = &self.auth.oauth;
        Some(match f {
            OAuthField::TokenUrl => &o.token_url,
            OAuthField::AuthUrl => &o.auth_url,
            OAuthField::ClientId => &o.client_id,
            OAuthField::ClientSecret => &o.client_secret,
            OAuthField::Username => &o.username,
            OAuthField::Password => &o.password,
            OAuthField::RedirectUri => &o.redirect_uri,
            OAuthField::Scope => &o.scope,
            OAuthField::AuthCode => &o.auth_code,
            OAuthField::AccessToken => &o.access_token,
            OAuthField::RefreshToken => &o.refresh_token,
            OAuthField::Grant | OAuthField::Preset | OAuthField::Pkce => return None,
        })
    }

    fn oauth_field_buf_mut(&mut self, f: OAuthField) -> Option<&mut String> {
        let o = &mut self.auth.oauth;
        Some(match f {
            OAuthField::TokenUrl => &mut o.token_url,
            OAuthField::AuthUrl => &mut o.auth_url,
            OAuthField::ClientId => &mut o.client_id,
            OAuthField::ClientSecret => &mut o.client_secret,
            OAuthField::Username => &mut o.username,
            OAuthField::Password => &mut o.password,
            OAuthField::RedirectUri => &mut o.redirect_uri,
            OAuthField::Scope => &mut o.scope,
            OAuthField::AuthCode => &mut o.auth_code,
            OAuthField::AccessToken => &mut o.access_token,
            OAuthField::RefreshToken => &mut o.refresh_token,
            OAuthField::Grant | OAuthField::Preset | OAuthField::Pkce => return None,
        })
    }

    fn multipart_cell_buf(&self, row: usize, column: MultipartColumn) -> Option<&String> {
        let r = self.body_multipart.get(row)?;
        Some(match column {
            MultipartColumn::Name => &r.name,
            MultipartColumn::Value => &r.value,
            MultipartColumn::ContentType => &r.content_type,
        })
    }

    fn multipart_cell_buf_mut(
        &mut self,
        row: usize,
        column: MultipartColumn,
    ) -> Option<&mut String> {
        let r = self.body_multipart.get_mut(row)?;
        Some(match column {
            MultipartColumn::Name => &mut r.name,
            MultipartColumn::Value => &mut r.value,
            MultipartColumn::ContentType => &mut r.content_type,
        })
    }

    fn kv_cell_buf(&self, which: KvWhich, row: usize, column: KvColumn) -> Option<&String> {
        let pair = match which {
            KvWhich::Headers => self.headers.get(row),
            KvWhich::Params => self.params.get(row),
            KvWhich::Form => self.body_form.get(row),
        }?;
        Some(match column {
            KvColumn::Key => &pair.key,
            KvColumn::Value => &pair.value,
        })
    }

    fn kv_cell_buf_mut(
        &mut self,
        which: KvWhich,
        row: usize,
        column: KvColumn,
    ) -> Option<&mut String> {
        let pair = match which {
            KvWhich::Headers => self.headers.get_mut(row),
            KvWhich::Params => self.params.get_mut(row),
            KvWhich::Form => self.body_form.get_mut(row),
        }?;
        Some(match column {
            KvColumn::Key => &mut pair.key,
            KvColumn::Value => &mut pair.value,
        })
    }

    fn handle_edit_key(&mut self, target: EditTarget, code: KeyCode) {
        match target {
            EditTarget::Url => self.edit_simple_string(code, false, true),
            EditTarget::Body => self.edit_simple_string(code, true, false),
            EditTarget::BodyContentType => self.edit_simple_string(code, false, false),
            EditTarget::BodyVariables => self.edit_simple_string(code, true, false),
            EditTarget::PreScript | EditTarget::PostScript => {
                self.edit_simple_string(code, true, false)
            }
            EditTarget::KvCell { which, row, column } => {
                self.edit_kv_cell(which, row, column, code);
            }
            EditTarget::MultipartCell { row, column } => {
                self.edit_multipart_cell(row, column, code);
            }
            EditTarget::AuthBearer
            | EditTarget::AuthBasicUsername
            | EditTarget::AuthBasicPassword
            | EditTarget::AuthApiKeyName
            | EditTarget::AuthApiKeyValue
            | EditTarget::AuthExtra(_) => {
                self.edit_simple_string(code, false, false)
            }
            EditTarget::OAuth(_) => self.edit_oauth_field(code),
            EditTarget::SettingsTimeout => self.edit_settings_number(code, true),
            EditTarget::SettingsMaxRedirects => self.edit_settings_number(code, false),
            // In the vim buffer, never the one-line editor.
            EditTarget::Asserts
            | EditTarget::TestsScript
            | EditTarget::Vars
            | EditTarget::Docs
            | EditTarget::Inherited => self.edit_target = None,
        }
    }

    fn edit_settings_number(&mut self, code: KeyCode, is_timeout: bool) {
        match code {
            KeyCode::Esc | KeyCode::Enter => {
                self.edit_target = None;
            }
            KeyCode::Backspace => {
                if is_timeout {
                    self.timeout_ms /= 10;
                } else {
                    self.max_redirects /= 10;
                }
                self.dirty = true;
            }
            KeyCode::Char(c) if c.is_ascii_digit() => {
                let d = c.to_digit(10).unwrap() as u64;
                if is_timeout {
                    self.timeout_ms = self.timeout_ms.saturating_mul(10).saturating_add(d);
                } else {
                    self.max_redirects =
                        (self.max_redirects as u64).saturating_mul(10).saturating_add(d) as u32;
                }
                self.dirty = true;
            }
            _ => {}
        }
    }

    /// Bracketed-paste insertion. Routes the pasted `text` into the
    /// active edit target at the current edit cursor. No-op when
    /// nothing is being edited. Newlines in the paste are preserved
    /// for `Body` / scripts / multi-line cells; for single-line
    /// fields (URL, header values) they're flattened to spaces so a
    /// stray copied newline doesn't truncate the field at insert.
    fn insert_pasted_text(&mut self, text: &str) {
        let Some(target) = self.edit_target else { return };
        // A `curl ...` pasted into the URL field fills the whole request.
        if target == EditTarget::Url && self.paste_curl_into_url(text) {
            return;
        }
        let allow_newline = matches!(
            target,
            EditTarget::Body
                | EditTarget::BodyVariables
                | EditTarget::PreScript
                | EditTarget::PostScript
                | EditTarget::KvCell { .. }
                | EditTarget::MultipartCell { .. }
        );
        // A single-line field takes the paste's first line.
        let normalised: String = if allow_newline {
            kludge_tab_api::paste_text(text)
        } else {
            kludge_tab_api::paste_line(text)
        };
        if normalised.is_empty() {
            return;
        }
        // The single-string targets (URL, body, headers, etc.) get
        // a direct `insert_str`. KV / multipart cells need to route
        // through their cell mutators so the underlying row state
        // updates correctly.
        match target {
            EditTarget::Url
            | EditTarget::Body
            | EditTarget::BodyContentType
            | EditTarget::BodyVariables
            | EditTarget::PreScript
            | EditTarget::PostScript
            | EditTarget::AuthBearer
            | EditTarget::AuthBasicUsername
            | EditTarget::AuthBasicPassword
            | EditTarget::AuthApiKeyName
            | EditTarget::AuthApiKeyValue
            | EditTarget::AuthExtra(_) => {
                let buf: &mut String = match target {
                    EditTarget::Url => &mut self.url,
                    EditTarget::Body => &mut self.body,
                    EditTarget::BodyContentType => &mut self.body_content_type,
                    EditTarget::BodyVariables => &mut self.body_variables,
                    EditTarget::PreScript => &mut self.pre_script,
                    EditTarget::PostScript => &mut self.post_script,
                    EditTarget::AuthBearer => &mut self.auth.bearer_token,
                    EditTarget::AuthBasicUsername => &mut self.auth.basic_username,
                    EditTarget::AuthBasicPassword => &mut self.auth.basic_password,
                    EditTarget::AuthApiKeyName => &mut self.auth.api_key_name,
                    EditTarget::AuthApiKeyValue => &mut self.auth.api_key_value,
                    EditTarget::AuthExtra(f) => self.auth.field_mut(f),
                    _ => unreachable!(),
                };
                let cursor = self.edit_cursor.min(buf.len());
                buf.insert_str(cursor, &normalised);
                self.edit_cursor = cursor + normalised.len();
                self.dirty = true;
            }
            EditTarget::KvCell { which, row, column } => {
                let prev_cursor = self.edit_cursor;
                if let Some(cell) = self.kv_cell_buf_mut(which, row, column) {
                    let cursor = prev_cursor.min(cell.len());
                    cell.insert_str(cursor, &normalised);
                    self.edit_cursor = cursor + normalised.len();
                    self.dirty = true;
                }
            }
            EditTarget::MultipartCell { row, column } => {
                let prev_cursor = self.edit_cursor;
                if let Some(cell) = self.multipart_cell_buf_mut(row, column) {
                    let cursor = prev_cursor.min(cell.len());
                    cell.insert_str(cursor, &normalised);
                    self.edit_cursor = cursor + normalised.len();
                    self.dirty = true;
                }
            }
            EditTarget::OAuth(f) => {
                let prev_cursor = self.edit_cursor;
                if let Some(cell) = self.oauth_field_buf_mut(f) {
                    let cursor = prev_cursor.min(cell.len());
                    cell.insert_str(cursor, &normalised);
                    self.edit_cursor = cursor + normalised.len();
                    self.dirty = true;
                    self.stamp_typed_token(f);
                }
            }
            // Numeric cells don't accept paste (would corrupt the
            // parse). Skip.
            EditTarget::SettingsTimeout
            | EditTarget::SettingsMaxRedirects
            | EditTarget::Asserts
            | EditTarget::TestsScript
            | EditTarget::Vars
            | EditTarget::Docs
            | EditTarget::Inherited => {}
        }
    }

    fn edit_simple_string(&mut self, code: KeyCode, allow_newline: bool, _dirty_track: bool) {
        let target = self.edit_target.unwrap();
        let buf: &mut String = match target {
            EditTarget::Url => &mut self.url,
            EditTarget::Body => &mut self.body,
            EditTarget::BodyContentType => &mut self.body_content_type,
            EditTarget::BodyVariables => &mut self.body_variables,
            EditTarget::PreScript => &mut self.pre_script,
            EditTarget::PostScript => &mut self.post_script,
            EditTarget::AuthBearer => &mut self.auth.bearer_token,
            EditTarget::AuthBasicUsername => &mut self.auth.basic_username,
            EditTarget::AuthBasicPassword => &mut self.auth.basic_password,
            EditTarget::AuthApiKeyName => &mut self.auth.api_key_name,
            EditTarget::AuthApiKeyValue => &mut self.auth.api_key_value,
            EditTarget::AuthExtra(f) => self.auth.field_mut(f),
            _ => return,
        };
        let cursor = self.edit_cursor.min(buf.len());
        match code {
            KeyCode::Esc => {
                self.edit_target = None;
                return;
            }
            KeyCode::Enter => {
                if allow_newline {
                    buf.insert(cursor, '\n');
                    self.edit_cursor = cursor + 1;
                    self.dirty = true;
                } else {
                    self.edit_target = None;
                }
                return;
            }
            KeyCode::Left => {
                self.edit_cursor = prev_char_boundary(buf, cursor);
            }
            KeyCode::Right => {
                self.edit_cursor = next_char_boundary(buf, cursor);
            }
            KeyCode::Home => {
                self.edit_cursor = 0;
            }
            KeyCode::End => {
                self.edit_cursor = buf.len();
            }
            KeyCode::Backspace => {
                if cursor > 0 {
                    let prev = prev_char_boundary(buf, cursor);
                    buf.replace_range(prev..cursor, "");
                    self.edit_cursor = prev;
                    self.dirty = true;
                }
            }
            KeyCode::Delete => {
                if cursor < buf.len() {
                    let next = next_char_boundary(buf, cursor);
                    buf.replace_range(cursor..next, "");
                    self.dirty = true;
                }
            }
            KeyCode::Char(c) => {
                let mut tmp = [0u8; 4];
                let s = c.encode_utf8(&mut tmp);
                buf.insert_str(cursor, s);
                self.edit_cursor = cursor + s.len();
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn edit_kv_cell(&mut self, which: KvWhich, row: usize, column: KvColumn, code: KeyCode) {
        match code {
            KeyCode::Esc | KeyCode::Enter => {
                self.edit_target = None;
                return;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let next_col = match column {
                    KvColumn::Key => KvColumn::Value,
                    KvColumn::Value => KvColumn::Key,
                };
                self.start_edit(EditTarget::KvCell {
                    which,
                    row,
                    column: next_col,
                });
                return;
            }
            _ => {}
        }
        let cursor = self.edit_cursor;
        let buf: Option<&mut String> = match which {
            KvWhich::Headers => self.headers.get_mut(row).map(|p| match column {
                KvColumn::Key => &mut p.key,
                KvColumn::Value => &mut p.value,
            }),
            KvWhich::Params => self.params.get_mut(row).map(|p| match column {
                KvColumn::Key => &mut p.key,
                KvColumn::Value => &mut p.value,
            }),
            KvWhich::Form => self.body_form.get_mut(row).map(|p| match column {
                KvColumn::Key => &mut p.key,
                KvColumn::Value => &mut p.value,
            }),
        };
        let Some(buf) = buf else {
            self.edit_target = None;
            return;
        };
        let cursor = cursor.min(buf.len());
        let mut new_cursor = cursor;
        let mut mutated = false;
        match code {
            KeyCode::Left => {
                new_cursor = prev_char_boundary(buf, cursor);
            }
            KeyCode::Right => {
                new_cursor = next_char_boundary(buf, cursor);
            }
            KeyCode::Home => {
                new_cursor = 0;
            }
            KeyCode::End => {
                new_cursor = buf.len();
            }
            KeyCode::Backspace => {
                if cursor > 0 {
                    let prev = prev_char_boundary(buf, cursor);
                    buf.replace_range(prev..cursor, "");
                    new_cursor = prev;
                    mutated = true;
                }
            }
            KeyCode::Delete => {
                if cursor < buf.len() {
                    let next = next_char_boundary(buf, cursor);
                    buf.replace_range(cursor..next, "");
                    mutated = true;
                }
            }
            KeyCode::Char(c) => {
                let mut tmp = [0u8; 4];
                let s = c.encode_utf8(&mut tmp);
                buf.insert_str(cursor, s);
                new_cursor = cursor + s.len();
                mutated = true;
            }
            _ => {}
        }
        self.edit_cursor = new_cursor;
        if mutated {
            self.dirty = true;
        }
    }

    fn handle_multipart_normal(&mut self, code: KeyCode) {
        let len = self.body_multipart.len();
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                if len > 0 {
                    self.multipart_cursor = (self.multipart_cursor + 1).min(len - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.multipart_cursor = self.multipart_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => self.multipart_cursor = 0,
            KeyCode::Char('G') | KeyCode::End => {
                if len > 0 {
                    self.multipart_cursor = len - 1;
                }
            }
            KeyCode::Char('m') => {
                if let Some(r) = self.body_multipart.get_mut(self.multipart_cursor) {
                    r.enabled = !r.enabled;
                    self.dirty = true;
                }
            }
            KeyCode::Char('a') => {
                self.body_multipart.push(MultipartRow::new());
                self.multipart_cursor = self.body_multipart.len() - 1;
                self.start_edit(EditTarget::MultipartCell {
                    row: self.multipart_cursor,
                    column: MultipartColumn::Name,
                });
                self.dirty = true;
            }
            KeyCode::Char('d') => self.dd_pending = true,
            KeyCode::Char('f') => {
                if let Some(r) = self.body_multipart.get_mut(self.multipart_cursor) {
                    r.is_file = !r.is_file;
                    self.dirty = true;
                }
            }
            KeyCode::Char('c') => {
                if !self.body_multipart.is_empty() {
                    self.start_edit(EditTarget::MultipartCell {
                        row: self.multipart_cursor,
                        column: MultipartColumn::ContentType,
                    });
                }
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                if !self.body_multipart.is_empty() {
                    self.start_edit(EditTarget::MultipartCell {
                        row: self.multipart_cursor,
                        column: MultipartColumn::Name,
                    });
                }
            }
            _ => {}
        }
    }

    fn edit_multipart_cell(&mut self, row: usize, column: MultipartColumn, code: KeyCode) {
        match code {
            KeyCode::Esc | KeyCode::Enter => {
                self.edit_target = None;
                return;
            }
            KeyCode::Tab => {
                let next = match column {
                    MultipartColumn::Name => MultipartColumn::Value,
                    MultipartColumn::Value => MultipartColumn::ContentType,
                    MultipartColumn::ContentType => MultipartColumn::Name,
                };
                self.start_edit(EditTarget::MultipartCell { row, column: next });
                return;
            }
            KeyCode::BackTab => {
                let prev = match column {
                    MultipartColumn::Name => MultipartColumn::ContentType,
                    MultipartColumn::Value => MultipartColumn::Name,
                    MultipartColumn::ContentType => MultipartColumn::Value,
                };
                self.start_edit(EditTarget::MultipartCell { row, column: prev });
                return;
            }
            _ => {}
        }
        let cursor = self.edit_cursor;
        let Some(r) = self.body_multipart.get_mut(row) else {
            self.edit_target = None;
            return;
        };
        let buf: &mut String = match column {
            MultipartColumn::Name => &mut r.name,
            MultipartColumn::Value => &mut r.value,
            MultipartColumn::ContentType => &mut r.content_type,
        };
        let cursor = cursor.min(buf.len());
        let mut new_cursor = cursor;
        let mut mutated = false;
        match code {
            KeyCode::Left => new_cursor = prev_char_boundary(buf, cursor),
            KeyCode::Right => new_cursor = next_char_boundary(buf, cursor),
            KeyCode::Home => new_cursor = 0,
            KeyCode::End => new_cursor = buf.len(),
            KeyCode::Backspace => {
                if cursor > 0 {
                    let prev = prev_char_boundary(buf, cursor);
                    buf.replace_range(prev..cursor, "");
                    new_cursor = prev;
                    mutated = true;
                }
            }
            KeyCode::Delete => {
                if cursor < buf.len() {
                    let next = next_char_boundary(buf, cursor);
                    buf.replace_range(cursor..next, "");
                    mutated = true;
                }
            }
            KeyCode::Char(c) => {
                let mut tmp = [0u8; 4];
                let s = c.encode_utf8(&mut tmp);
                buf.insert_str(cursor, s);
                new_cursor = cursor + s.len();
                mutated = true;
            }
            _ => {}
        }
        self.edit_cursor = new_cursor;
        if mutated {
            self.dirty = true;
        }
    }

    fn handle_prompt_key(&mut self, code: KeyCode) {
        let Some(prompt) = self.prompt.as_mut() else {
            return;
        };
        match prompt {
            Prompt::NewRequest(s) | Prompt::NewCollection(s) | Prompt::NewEnv(s) => match code {
                KeyCode::Char(c) => s.push(c),
                KeyCode::Backspace => {
                    s.pop();
                }
                KeyCode::Esc => self.prompt = None,
                KeyCode::Enter => self.submit_prompt(),
                _ => {}
            },
            Prompt::ProviderDelete(_) => match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.submit_prompt(),
                _ => self.prompt = None,
            },
            Prompt::Run(t) if code == KeyCode::Char('o') => {
                let t = t.clone();
                self.prompt = None;
                self.ask_run_options(t);
            }
            Prompt::TreeDelete(_) | Prompt::CloseTab | Prompt::Run(_) | Prompt::ClearJar => {
                match code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => self.submit_prompt(),
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => self.prompt = None,
                    _ => {}
                }
            }
        }
    }

    /// The profile vars `{{KEY}}` sees, lowest first so later wins: the
    /// `shared` profile's `env` then `http` part (when it exists and isn't
    /// the active one), then the active profile's `env` then `http` part.
    /// So `http` beats `env`, and the active profile beats `shared`.
    fn active_env_vars_map(&self) -> BTreeMap<String, String> {
        let vars = |e: &Env| {
            e.env
                .iter()
                .chain(e.http.iter())
                .filter(|p| !p.key.is_empty())
                // A placeholder (a key created in another profile, not
                // filled here) or an empty seeded cloud key (`AWS_REGION`,
                // ...) is unset: it neither overrides `shared` / collection
                // vars nor turns `{{KEY}}` into "". Any other empty value
                // still substitutes as "" (unchanged).
                .filter(|p| !p.is_unset())
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect::<Vec<_>>()
        };
        let mut out = BTreeMap::new();
        if self.env_active != SHARED_PROFILE
            && let Some(shared) = self.envs.iter().find(|e| e.name == SHARED_PROFILE)
        {
            out.extend(vars(shared));
        }
        if let Some(e) = self.active_env.and_then(|i| self.envs.get(i)) {
            out.extend(vars(e));
        }
        out
    }

    /// `text` with every `{{KEY}}` resolved the way a send would
    /// (collection vars, then `shared`, then the active profile; `http`
    /// before `env` within each).
    pub fn resolve_vars(&self, text: &str) -> String {
        apply_vars(text, &self.merged_vars_map())
    }

    /// This session's HTTP profile name (`{{KEY}}`; tests).
    pub fn active_env_name(&self) -> &str {
        &self.env_active
    }

    /// The app profile this session's shell last gave (tests).
    pub fn app_profile_name(&self) -> &str {
        &self.app_profile
    }

    /// True while a profile load is in flight or wanted (tests settle on it).
    pub fn env_loading(&self) -> bool {
        self.env_rx.is_some() || self.env_reload_wanted
    }

    /// Cookies from the active env that match the given URL host.
    /// Domain match is exact-or-suffix; path is ignored for v1.
    fn cookies_for_url(&self, url: &str) -> Vec<(String, String)> {
        let host = match host_of(url) {
            Some(h) => h,
            None => return Vec::new(),
        };
        let now = now_secs();
        let Some(idx) = self.active_env else {
            return Vec::new();
        };
        let Some(env) = self.envs.get(idx) else {
            return Vec::new();
        };
        env.cookies
            .iter()
            .filter(|c| matches_host(&c.domain, &host) && !c.is_expired(now))
            .map(|c| (c.name.clone(), c.value.clone()))
            .collect()
    }

    /// Parse `Set-Cookie` headers from the response into the active
    /// env's cookie jar. Existing cookies with the same `(name,
    /// domain)` are replaced; expired cookies are dropped.
    fn apply_set_cookies(&mut self, request_url: &str, headers: &[(String, String)]) {
        let Some(idx) = self.active_env else { return };
        let host = host_of(request_url).unwrap_or_default();
        let now = now_secs();
        let Some(env) = self.envs.get_mut(idx) else { return };
        let mut touched = false;
        for (k, v) in headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        {
            let _ = k;
            if let Some(parsed) = parse_set_cookie(v, &host) {
                if parsed.is_expired(now) {
                    env.cookies.retain(|c| {
                        !(c.name == parsed.name && c.domain == parsed.domain)
                    });
                } else {
                    env.cookies.retain(|c| {
                        !(c.name == parsed.name && c.domain == parsed.domain)
                    });
                    env.cookies.push(parsed);
                }
                touched = true;
            }
        }
        if touched {
            // Drop already-expired stragglers while we're here.
            env.cookies.retain(|c| !c.is_expired(now));
            let _ = self.save_env_cookies(idx);
        }
    }

    /// Build the variable map used at send time, lowest first: the
    /// collection's vars, its folders' (outer to inner, `inherit.rs`),
    /// then the profiles (`active_env_vars_map`).
    fn merged_vars_map(&self) -> BTreeMap<String, String> {
        let folder = self.current_place().map(|(_, f)| f).unwrap_or_default();
        self.vars_map_for(self.active_collection_idx(), &folder)
    }

    /// The `{{KEY}}` map for a request in `folder` of collection `col`.
    fn vars_map_for(&self, col: Option<usize>, folder: &str) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        if let Some(c) = col.and_then(|i| self.collections.get(i)) {
            out.extend(inherit::vars_for(c, folder));
        }
        for (k, v) in self.active_env_vars_map() {
            out.insert(k, v);
        }
        // An entry's vars (8.1) over the profile's; a `--var` is already
        // left out of them.
        for (k, v) in &self.entry_vars {
            out.insert(k.clone(), v.clone());
        }
        out
    }

    /// Everything a send of the live request needs (the working copy,
    /// inheritance applied).
    fn live_job(&self) -> SendJob {
        let (col, folder) = match self.current_place() {
            Some((c, f)) => (Some(c), f),
            None => (None, String::new()),
        };
        let mut r = request_of!(self);
        r.folder = folder;
        if let Some(SidebarRef::Request { col, req }) = self.current
            && let Some(saved) = self.collections.get(col).and_then(|c| c.requests.get(req))
        {
            r.name = saved.name.clone();
        }
        self.job_for(col, &r)
    }

    /// The live request's job for a send: [`Self::live_job`] with the
    /// one-shot auth (`send_auth`) taken and applied - the effective auth
    /// replaced by the preset / the bearer token, every `Authorization`
    /// header dropped for it - and what the history row records of it
    /// kept in `sent_auth`.
    pub(crate) fn send_job(&mut self) -> SendJob {
        let mut job = self.live_job();
        let o = self.send_auth.take();
        self.sent_auth = o.as_ref().map(|o| o.recorded());
        if let Some(o) = o {
            job.state
                .headers
                .retain(|h| !h.key.trim().eq_ignore_ascii_case("authorization"));
            match o {
                request_edit::AuthOverride::Preset(p) => {
                    job.preset = self.preset_config_for(&p);
                    job.state.auth = Auth {
                        preset: p,
                        ..Auth::default()
                    };
                }
                request_edit::AuthOverride::Bearer(t) => {
                    job.preset = None;
                    job.state.auth = Auth {
                        kind: AuthKind::Bearer,
                        bearer_token: t,
                        ..Auth::default()
                    };
                }
            }
            job.auth_src = AuthSrc::Request;
        }
        job
    }

    /// A send job for request `r` of collection `col`: its inherited
    /// headers and auth, the `{{KEY}}` map, the cookies for its URL, the
    /// connection (the profile's reserved keys), its scripts and checks.
    fn job_for(&self, col: Option<usize>, r: &SavedRequest) -> SendJob {
        let c = col.and_then(|i| self.collections.get(i));
        let (headers, auth) = inherit::effective(c, &r.folder, &r.headers, &r.auth);
        let preset = auth.preset.clone();
        let auth_src = match (r.auth.kind, c) {
            (AuthKind::Inherit, Some(c)) => match inherit::auth_origin(c, &r.folder) {
                Some(f) if f.is_empty() => AuthSrc::Collection,
                Some(f) => AuthSrc::Folder(f),
                None => AuthSrc::Request,
            },
            _ => AuthSrc::Request,
        };
        let mut env_vars = self.vars_map_for(col, &r.folder);
        // `vars:pre-request`: the request's own, over everything else.
        for p in r.vars_pre.iter().filter(|p| p.enabled && !p.key.is_empty()) {
            let v = apply_vars(&p.value, &env_vars);
            env_vars.insert(p.key.clone(), v);
        }
        let env_name = self
            .active_env
            .and_then(|i| self.envs.get(i))
            .map(|e| e.name.clone())
            .unwrap_or_default();
        // `:id` path params fill their URL segments and leave the query.
        let (url, params) = resolve_path_params(r.url.trim(), &r.params);
        let cookies = self.cookies_for_url(&apply_vars(&url, &env_vars));
        // Bruno's order: collection, folders (outer to inner), request
        // before; the request, folders (inner to outer), collection after;
        // then the tests blocks the same way.
        let layers = c
            .map(|c| inherit::script_layers(c, &r.folder))
            .unwrap_or_default();
        let js = ScriptLang::Js;
        let mut pre: Vec<scripts::Segment> = layers
            .iter()
            .filter_map(|(l, p, _, _)| scripts::Segment::new(format!("{l} pre-request"), js, p))
            .collect();
        pre.extend(scripts::Segment::new("request pre-request", r.pre_lang, &r.pre_script));
        let mut post: Vec<scripts::Segment> = Vec::new();
        post.extend(scripts::Segment::new("request post-response", r.post_lang, &r.post_script));
        post.extend(layers.iter().rev().filter_map(|(l, _, p, _)| {
            scripts::Segment::new(format!("{l} post-response"), js, p)
        }));
        post.extend(scripts::Segment::new("request tests", r.post_lang, &r.tests));
        post.extend(
            layers
                .iter()
                .rev()
                .filter_map(|(l, _, _, t)| scripts::Segment::new(format!("{l} tests"), js, t)),
        );
        let cwd = c
            .map(|c| c.linked_path.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| self.ctx.cwd().to_string_lossy().into_owned());
        SendJob {
            state: WorkingState {
                method: r.method.clone(),
                url,
                headers,
                params,
                body: r.body.clone(),
                body_kind: r.body_kind,
                body_content_type: r.body_content_type.clone(),
                body_variables: r.body_variables.clone(),
                body_form: r.body_form.clone(),
                body_multipart: r.body_multipart.clone(),
                auth,
            },
            cookies,
            conn: self.conn_for(r.timeout_ms, r.follow_redirects, r.max_redirects),
            env_name,
            env_vars,
            pre,
            post,
            vars_post: r
                .vars_post
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect(),
            child_env: self.ctx.child_env(),
            checks: r.asserts.clone(),
            name: r.name.clone(),
            cwd,
            auth_src,
            // The effective auth's: the request's own, else (`Inherit`)
            // the folder's / collection's.
            preset: self.preset_config_for(&preset),
            kv: self.kv.clone(),
        }
    }

    fn send_request(&mut self) {
        if matches!(
            self.response,
            ResponseState::Pending { .. } | ResponseState::Streaming(_)
        ) {
            self.set_status(
                "send already in flight (Esc stops a stream)".into(),
                StatusKind::Info,
            );
            return;
        }
        let url_raw = self.url.trim().to_string();
        if url_raw.is_empty() {
            self.set_status("url is empty".into(), StatusKind::Error);
            return;
        }
        // WebSocket method short-circuits the HTTP pipeline. Any
        // existing WS session is dropped (sender goes away, writer
        // task exits) before the new one starts so we don't leak.
        if METHODS[self.method_idx] == "WS" {
            self.start_ws_session(url_raw);
            return;
        }

        let job = self.send_job();
        for n in &job.conn.notes {
            self.set_status(format!("profile {n} (ignored)"), StatusKind::Error);
        }
        let method = job.state.method.clone();
        let (tx, rx) = mpsc::channel::<SendMsg>();
        self.send_rx = Some(rx);
        self.response = ResponseState::Pending {
            method: method.clone(),
            url: url_raw.clone(),
        };
        self.script_logs = ScriptLogs::default();
        if job.conn.notes.is_empty() {
            if self.dirty {
                // The edits live in this window only until `S`.
                self.set_status(UNSAVED_SENT.into(), StatusKind::Info);
            } else {
                self.set_status(format!("sending: {method} {url_raw}"), StatusKind::Info);
            }
        }
        let task = self.rt.spawn(run_send_pipeline(tx, job));
        self.send_abort = Some(task.abort_handle());
    }

    /// Open (or replace) a WebSocket session against `url`. The
    /// `tokio_tungstenite` connect happens on the runtime; the
    /// reader and writer tasks bridge to the sync UI via
    /// `std::sync::mpsc`-style channels. Dropping the `WsSession`
    /// (e.g. by reassigning `self.ws_session`) closes the
    /// outbound channel, which makes the writer task exit, which
    /// drops the socket.
    fn start_ws_session(&mut self, url: String) {
        // Drop any prior session first — its sender goes out of
        // scope, the writer task exits, and the reader task hits
        // EOF naturally.
        self.ws_session = None;

        let resolved = apply_vars(&url, &self.merged_vars_map());
        let (server_tx, server_rx) = mpsc::channel::<WsServerMsg>();
        let (outbound_tx, mut outbound_rx) =
            tokio::sync::mpsc::unbounded_channel::<String>();

        self.set_status(format!("ws connect: {resolved}"), StatusKind::Info);
        let tx_for_task = server_tx.clone();
        self.rt.spawn(async move {
            use futures_util::{SinkExt, StreamExt};
            use tokio_tungstenite::tungstenite::Message;
            let _ = tx_for_task.send(WsServerMsg::Status(WsStatus::Connecting));
            let ws = match tokio_tungstenite::connect_async(&resolved).await {
                Ok((s, _resp)) => s,
                Err(e) => {
                    let _ = tx_for_task.send(WsServerMsg::Status(WsStatus::Error(format!(
                        "{e}"
                    ))));
                    return;
                }
            };
            let _ = tx_for_task.send(WsServerMsg::Status(WsStatus::Open));

            let (mut sink, mut stream) = ws.split();

            // Writer task: pulls outbound strings, sends as Text.
            let writer = tokio::spawn(async move {
                while let Some(text) = outbound_rx.recv().await {
                    if sink.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                let _ = sink.close().await;
            });

            // Reader loop: forward Text frames; surface Close.
            while let Some(msg) = stream.next().await {
                match msg {
                    Ok(Message::Text(t)) => {
                        if tx_for_task
                            .send(WsServerMsg::Inbound(t.to_string()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(Message::Binary(b)) => {
                        // Surface binary as a marker; not rendering raw bytes.
                        if tx_for_task
                            .send(WsServerMsg::Inbound(format!(
                                "<binary {} bytes>",
                                b.len()
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(Message::Close(frame)) => {
                        let detail = frame
                            .map(|f| format!("code {} {}", f.code, f.reason))
                            .unwrap_or_else(|| "no frame".into());
                        let _ = tx_for_task.send(WsServerMsg::Status(WsStatus::Closed(detail)));
                        break;
                    }
                    Ok(_) => {} // Ping / Pong / Frame — ignore in v2.0.
                    Err(e) => {
                        let _ = tx_for_task.send(WsServerMsg::Status(WsStatus::Error(format!(
                            "{e}"
                        ))));
                        break;
                    }
                }
            }
            writer.abort();
        });

        self.ws_session = Some(WsSession {
            url,
            status: WsStatus::Connecting,
            messages: vec![WsMessage::System("connecting...".into())],
            outbound_tx: Some(outbound_tx),
            rx: server_rx,
            input: String::new(),
            editing: false,
        });
    }

    /// Drain server-side WS messages onto the live session. Called
    /// every loop tick from `Tab::poll`. No-op when no session is open.
    /// Returns whether any message arrived.
    fn drain_ws(&mut self) -> bool {
        let Some(session) = self.ws_session.as_mut() else {
            return false;
        };
        let mut changed = false;
        loop {
            match session.rx.try_recv() {
                Ok(WsServerMsg::Status(status)) => {
                    changed = true;
                    let label = match &status {
                        WsStatus::Connecting => "connecting...".to_string(),
                        WsStatus::Open => "open".into(),
                        WsStatus::Closed(detail) => format!("closed ({detail})"),
                        WsStatus::Error(e) => format!("error: {e}"),
                    };
                    session.messages.push(WsMessage::System(label));
                    // On close / error the writer is going away;
                    // drop the outbound sender so the user can't
                    // queue more sends against a dead socket.
                    if matches!(status, WsStatus::Closed(_) | WsStatus::Error(_)) {
                        session.outbound_tx = None;
                    }
                    session.status = status;
                }
                Ok(WsServerMsg::Inbound(text)) => {
                    changed = true;
                    session.messages.push(WsMessage::Received(text));
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    session.outbound_tx = None;
                    break;
                }
            }
        }
        changed
    }

    fn ws_send_input(&mut self) {
        let Some(session) = self.ws_session.as_mut() else { return };
        let text = std::mem::take(&mut session.input);
        if text.is_empty() {
            return;
        }
        if let Some(tx) = session.outbound_tx.as_ref() {
            if tx.send(text.clone()).is_ok() {
                session.messages.push(WsMessage::Sent(text));
            } else {
                session.messages.push(WsMessage::System(
                    "send failed: writer task gone".into(),
                ));
                session.outbound_tx = None;
            }
        } else {
            session.messages.push(WsMessage::System(
                "send refused: socket not open".into(),
            ));
        }
    }

    /// Merge a send's messages: a streamed head and chunks, then the
    /// result. Returns whether anything arrived.
    fn drain_send(&mut self) -> bool {
        let mut any = false;
        while let Some(rx) = self.send_rx.as_ref() {
            let msg = match rx.try_recv() {
                Ok(m) => m,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.send_rx = None;
                    self.send_abort = None;
                    break;
                }
            };
            any = true;
            match msg {
                SendMsg::Head {
                    status,
                    status_text,
                    headers,
                    started,
                } => self.stream_head(status, status_text, headers, started),
                SendMsg::Chunk(text) => self.stream_chunk(&text),
                SendMsg::Done {
                    response,
                    pre_log,
                    post_log,
                    env_updates,
                    oauth,
                    preset,
                    ..
                } => {
                    let (passed, total) = asserts::tally(&response.checks);
                    let checks = if total > 0 {
                        format!(" | checks {passed}/{total}")
                    } else {
                        String::new()
                    };
                    let token = self.apply_oauth_result(oauth, None);
                    let token = format!("{token}{}", self.note_preset(preset));
                    let unsaved = if self.dirty {
                        format!(" | {UNSAVED_SENT}")
                    } else {
                        String::new()
                    };
                    self.set_status(
                        format!(
                            "{} {} | {} ms{unsaved}{checks}{token}",
                            response.status, response.status_text, response.elapsed_ms
                        ),
                        if passed < total || token.starts_with(" | token refresh failed") {
                            StatusKind::Error
                        } else {
                            StatusKind::Info
                        },
                    );
                    self.apply_set_cookies(&response.url, &response.headers);
                    let mut response = response;
                    response.history_ts = self.append_history(&response);
                    // A stream that ended keeps its place when the text is
                    // what was shown (not re-laid out as JSON).
                    let keep =
                        matches!(self.response, ResponseState::Streaming(_)) && !response.doc.json;
                    if !keep {
                        self.resp_view =
                            response::RespView::for_doc(&response.doc, self.resp_view.full);
                    }
                    self.response = ResponseState::Done(response);
                    self.script_logs = ScriptLogs {
                        pre: pre_log,
                        post: post_log,
                    };
                    self.apply_env_updates(env_updates);
                    self.send_rx = None;
                    self.send_abort = None;
                }
                SendMsg::Error {
                    message,
                    pre_log,
                    post_log,
                    env_updates,
                    oauth,
                    preset,
                    ..
                } => {
                    let token = self.apply_oauth_result(oauth, None);
                    let token = format!("{token}{}", self.note_preset(preset));
                    self.set_status(format!("send failed: {message}{token}"), StatusKind::Error);
                    self.response = ResponseState::Error(message);
                    self.script_logs = ScriptLogs {
                        pre: pre_log,
                        post: post_log,
                    };
                    self.apply_env_updates(env_updates);
                    self.send_rx = None;
                    self.send_abort = None;
                }
            }
        }
        any
    }

    /// A send's token refresh: the new tokens onto the auth they came from
    /// (the live request's - or, for a runner step, `req`'s saved one - or
    /// the folder's / collection's it inherits, saved); the status suffix.
    pub(crate) fn apply_oauth_result(
        &mut self,
        oauth: Option<(AuthSrc, Result<oauth::Refreshed, String>)>,
        req: Option<(usize, usize)>,
    ) -> String {
        let Some((src, res)) = oauth else {
            return String::new();
        };
        let r = match res {
            Ok(r) => r,
            Err(e) => return format!(" | token refresh failed: {e}"),
        };
        let col = match req {
            Some((col, _)) => Some(col),
            None => self.current_place().map(|(c, _)| c),
        };
        match src {
            AuthSrc::Request => match req {
                Some((col, ri)) => {
                    if let Some(saved) = self.collections.get_mut(col).and_then(|c| c.requests.get_mut(ri)) {
                        r.apply(&mut saved.auth.oauth);
                        let _ = self.save_collection(col);
                    }
                }
                None => {
                    r.apply(&mut self.auth.oauth);
                    // A clean tab stays clean: the saved request gets the
                    // tokens too.
                    match self.current {
                        Some(SidebarRef::Request { col, req }) if !self.dirty => {
                            if let Some(saved) =
                                self.collections.get_mut(col).and_then(|c| c.requests.get_mut(req))
                            {
                                r.apply(&mut saved.auth.oauth);
                                let _ = self.save_collection(col);
                            }
                        }
                        _ => self.dirty = true,
                    }
                }
            },
            AuthSrc::Collection | AuthSrc::Folder(_) => {
                if let Some(col) = col
                    && let Some(c) = self.collections.get_mut(col)
                {
                    let auth = match &src {
                        AuthSrc::Folder(f) => c.folder_settings.get_mut(f).map(|s| &mut s.auth),
                        _ => Some(&mut c.auth),
                    };
                    if let Some(a) = auth {
                        r.apply(&mut a.oauth);
                        let _ = self.save_collection(col);
                    }
                }
            }
        }
        " | token refreshed".into()
    }

    /// Merge sends that finished in request tabs that aren't in front
    /// (their channel is parked in the slot): each tab in turn is brought
    /// up, drained and put back. Returns whether any arrived.
    fn drain_background_sends(&mut self) -> bool {
        let active = self.active_slot;
        let mut any = false;
        for i in 0..self.slots.len() {
            if i == active || self.slots[i].send_rx.is_none() {
                continue;
            }
            self.switch_slot(i);
            any |= self.drain_send();
            self.switch_slot(active);
        }
        any
    }

    /// Merge a finished OAuth token fetch. Returns whether a result arrived.
    fn drain_oauth(&mut self) -> bool {
        let Some(rx) = self.oauth_rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok((
                key,
                OAuthMsg::Done {
                    access_token,
                    refresh_token,
                    expires_in,
                },
            )) => {
                let now = now_secs();
                let r = oauth::Refreshed {
                    access_token,
                    refresh_token,
                    expires_at: if expires_in > 0 { now + expires_in } else { 0 },
                    fetched_at: now,
                    token_key: key,
                };
                r.apply(&mut self.auth.oauth);
                // In the shared cache too, so a send under this profile
                // (here or in another tab) takes it after a switch back.
                let o = &self.auth.oauth;
                oauth::store_token(
                    &*self.kv,
                    &r.token_key,
                    &oauth::CachedToken {
                        access_token: o.access_token.clone(),
                        refresh_token: o.refresh_token.clone(),
                        expires_at: o.expires_at,
                        fetched_at: now,
                    },
                );
                self.dirty = true;
                self.set_status("oauth: token received".into(), StatusKind::Info);
                self.oauth_rx = None;
            }
            Ok((_, OAuthMsg::Error(e))) => {
                self.set_status(format!("oauth failed: {e}"), StatusKind::Error);
                self.oauth_rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.oauth_rx = None;
                return false;
            }
        }
        true
    }

    fn start_oauth_authorize(&mut self) {
        if !matches!(self.auth.oauth.grant, OAuthGrant::AuthorizationCode) {
            self.set_status(
                "oauth: 'g' is for Authorization code | press `f` to fetch tokens".into(),
                StatusKind::Info,
            );
            return;
        }
        let env_vars = self.merged_vars_map();
        let auth_url = apply_vars(&self.auth.oauth.auth_url, &env_vars);
        let client_id = apply_vars(&self.auth.oauth.client_id, &env_vars);
        let redirect_uri = apply_vars(&self.auth.oauth.redirect_uri, &env_vars);
        let scope = apply_vars(&self.auth.oauth.scope, &env_vars);
        if auth_url.is_empty() || client_id.is_empty() || redirect_uri.is_empty() {
            self.set_status(
                "oauth: Auth URL, Client ID and Redirect URI are required".into(),
                StatusKind::Error,
            );
            return;
        }
        let state = random_b64url(16);
        let mut params: Vec<(String, String)> = vec![
            ("response_type".into(), "code".into()),
            ("client_id".into(), client_id),
            ("redirect_uri".into(), redirect_uri),
            ("state".into(), state.clone()),
        ];
        if !scope.is_empty() {
            params.push(("scope".into(), scope));
        }
        let verifier = if self.auth.oauth.pkce {
            let v = random_b64url(48);
            let challenge = pkce_challenge(&v);
            params.push(("code_challenge".into(), challenge));
            params.push(("code_challenge_method".into(), "S256".into()));
            v
        } else {
            String::new()
        };
        let qs = serde_urlencoded::to_string(&params).unwrap_or_default();
        let sep = if auth_url.contains('?') { "&" } else { "?" };
        let full = format!("{}{}{}", auth_url, sep, qs);
        self.auth.oauth.last_state = state;
        self.auth.oauth.last_code_verifier = verifier;
        self.dirty = true;
        let copied = match arboard::Clipboard::new() {
            Ok(mut cb) => cb.set_text(&full).is_ok(),
            Err(_) => false,
        };
        let msg = if copied {
            format!("oauth: auth URL copied to clipboard | {}", full)
        } else {
            format!("oauth: open in browser -> {}", full)
        };
        self.set_status(msg, StatusKind::Info);
    }

    fn fetch_oauth_token(&mut self) {
        if self.oauth_rx.is_some() {
            self.set_status("oauth: fetch already in flight".into(), StatusKind::Info);
            return;
        }
        let env_vars = self.merged_vars_map();
        let token_url = apply_vars(&self.auth.oauth.token_url, &env_vars);
        if token_url.is_empty() {
            self.set_status("oauth: Token URL is required".into(), StatusKind::Error);
            return;
        }
        let client_id = apply_vars(&self.auth.oauth.client_id, &env_vars);
        let client_secret = apply_vars(&self.auth.oauth.client_secret, &env_vars);
        let scope = apply_vars(&self.auth.oauth.scope, &env_vars);

        let mut form: Vec<(String, String)> = Vec::new();
        match self.auth.oauth.grant {
            OAuthGrant::ClientCredentials => {
                form.push(("grant_type".into(), "client_credentials".into()));
                if !scope.is_empty() {
                    form.push(("scope".into(), scope));
                }
            }
            OAuthGrant::Password => {
                let username = apply_vars(&self.auth.oauth.username, &env_vars);
                let password = apply_vars(&self.auth.oauth.password, &env_vars);
                if username.is_empty() {
                    self.set_status(
                        "oauth: Username required for password grant".into(),
                        StatusKind::Error,
                    );
                    return;
                }
                form.push(("grant_type".into(), "password".into()));
                form.push(("username".into(), username));
                form.push(("password".into(), password));
                if !scope.is_empty() {
                    form.push(("scope".into(), scope));
                }
            }
            OAuthGrant::RefreshToken => {
                if self.auth.oauth.refresh_token.trim().is_empty() {
                    self.set_status(
                        "oauth: paste a refresh token first (Refresh token field)".into(),
                        StatusKind::Error,
                    );
                    return;
                }
                form = oauth::refresh_form(&self.auth.oauth, &env_vars);
            }
            OAuthGrant::AuthorizationCode => {
                let raw_code = apply_vars(&self.auth.oauth.auth_code, &env_vars);
                let redirect_uri = apply_vars(&self.auth.oauth.redirect_uri, &env_vars);
                let code = extract_oauth_code(&raw_code).unwrap_or(raw_code);
                if code.is_empty() {
                    self.set_status(
                        "oauth: Auth code required (paste from browser redirect)".into(),
                        StatusKind::Error,
                    );
                    return;
                }
                form.push(("grant_type".into(), "authorization_code".into()));
                form.push(("code".into(), code));
                if !redirect_uri.is_empty() {
                    form.push(("redirect_uri".into(), redirect_uri));
                }
                if self.auth.oauth.pkce && !self.auth.oauth.last_code_verifier.is_empty() {
                    form.push((
                        "code_verifier".into(),
                        self.auth.oauth.last_code_verifier.clone(),
                    ));
                }
            }
        }
        if !client_id.is_empty() {
            form.push(("client_id".into(), client_id.clone()));
        }
        if !client_secret.is_empty() {
            form.push(("client_secret".into(), client_secret.clone()));
        }

        // The key the token will belong to: this profile's, as the fetch
        // starts.
        let key = oauth::manual_cache_key(&self.auth.oauth, &env_vars);
        let (tx, rx) = mpsc::channel::<(String, OAuthMsg)>();
        self.oauth_rx = Some(rx);
        self.set_status(format!("oauth: fetching from {}", token_url), StatusKind::Info);

        self.rt.spawn(async move {
            let res = perform_oauth_token_fetch(token_url, form, client_id, client_secret).await;
            let _ = tx.send((key, res));
        });
    }

    fn apply_env_updates(&mut self, updates: Vec<(String, String)>) {
        if updates.is_empty() {
            return;
        }
        let Some(i) = self.active_env else { return };
        let Some(env) = self.envs.get_mut(i) else { return };
        for (k, v) in updates {
            // Where the key lives (`http` first, as `{{KEY}}` reads it);
            // a new key goes to `http`.
            let vars = if env.http.iter().any(|p| p.key == k) || !env.env.iter().any(|p| p.key == k)
            {
                &mut env.http
            } else {
                &mut env.env
            };
            match vars.iter_mut().find(|p| p.key == k) {
                Some(p) => {
                    p.value = v;
                    p.placeholder = false;
                }
                None => vars.push(EnvVar::new(&k, &v)),
            }
        }
        self.save_active_env();
        self.sync_prof_grid();
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        if let Some(prompt) = &self.prompt {
            let line = match prompt {
                Prompt::NewRequest(input) => prompt_line(
                    " new request ",
                    Color::LightCyan,
                    None,
                    input,
                    "  (Enter save | Esc cancel)",
                ),
                Prompt::NewCollection(input) => prompt_line(
                    " new collection ",
                    Color::LightCyan,
                    None,
                    input,
                    "  (Enter save | Esc cancel)",
                ),
                Prompt::NewEnv(input) => prompt_line(
                    " new env ",
                    Color::LightCyan,
                    None,
                    input,
                    "  (Enter save | Esc cancel)",
                ),
                Prompt::TreeDelete(target) => Line::from(vec![
                    Span::styled(
                        " delete ",
                        Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        self.tree_delete_label(target),
                        Style::default().fg(Color::LightRed).bold(),
                    ),
                    Span::styled(" ? (y/n) ", Style::default().fg(Color::DarkGray)),
                ]),
                Prompt::Run(target) => Line::from(vec![
                    Span::styled(
                        " run ",
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::LightYellow)
                            .bold(),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        self.run_label(target),
                        Style::default().fg(Color::LightYellow).bold(),
                    ),
                    Span::styled(
                        " in order (sends them all)? y run  o options  n cancel ",
                        Style::default().fg(Color::DarkGray),
                    ),
                ]),
                Prompt::ProviderDelete(name) => Line::from(vec![
                    Span::styled(
                        " delete ",
                        Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("provider entry {}", providers::cut(name, 60)),
                        Style::default().fg(Color::LightRed).bold(),
                    ),
                    Span::styled(
                        " ? (y deletes, any other key keeps it) ",
                        Style::default().fg(Color::DarkGray),
                    ),
                ]),
                Prompt::ClearJar => Line::from(vec![
                    Span::styled(
                        " clear jar ",
                        Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                    ),
                    Span::styled(
                        format!(
                            " delete all {} cookie(s) of http:{}? (y/n) ",
                            self.jar().len(),
                            self.env_active
                        ),
                        Style::default().fg(Color::LightRed),
                    ),
                ]),
                Prompt::CloseTab => Line::from(vec![
                    Span::styled(
                        " close tab ",
                        Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                    ),
                    Span::styled(
                        " it has unsaved edits (S saves) - close anyway? (y/n) ",
                        Style::default().fg(Color::LightRed),
                    ),
                ]),
            };
            kludge_tab_api::place_cursor_at_mark(frame, area, std::slice::from_ref(&line), false);
            frame.render_widget(Paragraph::new(line), area);
            return;
        }
        // `{{var}}` hover wins over the empty/idle footer so the value
        // surfaces while the user is editing — but a real status
        // message (e.g. "send failed") still takes priority since
        // those are more urgent.
        if self.status.is_none()
            && let Some((name, value)) = self.current_var_hover()
        {
            let line = match value {
                Some(v) => {
                    let preview: String = v.chars().take(120).collect();
                    let suffix = if v.chars().count() > 120 { "..." } else { "" };
                    Line::from(vec![
                        Span::styled(
                            format!(" {{{{{name}}}}} = "),
                            Style::default().fg(Color::DarkGray),
                        ),
                        Span::styled(
                            format!("{preview}{suffix}"),
                            Style::default().fg(Color::LightCyan),
                        ),
                    ])
                }
                None => Line::from(vec![
                    Span::styled(
                        format!(" {{{{{name}}}}} "),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::styled(
                        "<unset>",
                        Style::default().fg(Color::LightRed).italic(),
                    ),
                ]),
            };
            frame.render_widget(Paragraph::new(line), area);
            return;
        }
        let line = if let Some((msg, kind)) = &self.status {
            let color = match kind {
                StatusKind::Info => Color::LightGreen,
                StatusKind::Error => Color::LightRed,
            };
            Line::from(Span::styled(msg.clone(), Style::default().fg(color)))
        } else {
            Line::raw("")
        };
        frame.render_widget(Paragraph::new(line), area);
    }
}

impl Tab for HttpTab {
    fn name(&self) -> &str {
        "HTTP"
    }

    fn captures_input(&self) -> bool {
        self.edit_target.is_some()
            || self.body_edit.is_some()
            || self.resp_captures()
            || self.prompt.is_some()
            || self.providers_typing()
            || self.tree.captures()
            || self.coll_vars_capture()
            || self.prof_raw.is_some()
            || self.profiles_capture()
            || self.runner.view.is_some()
            || self.popup.is_some()
            || self.ws_session.as_ref().map(|s| s.editing).unwrap_or(false)
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending.take()
    }

    /// The runner's results, a full-size response and its diff capture
    /// keys without anything being typed: the global leader chords still
    /// apply there. Not while a field, a form, a buffer, a search / filter
    /// line or a chord prefix has the keys.
    fn allows_leader(&self) -> bool {
        let typing = self.edit_target.is_some()
            || self.body_edit.is_some()
            || self.prompt.is_some()
            || self.providers_typing()
            || self.history_open
            || self.tree.captures()
            || self.coll_vars_capture()
            || self.prof_raw.is_some()
            || self.profiles_capture()
            || self.ws_session.as_ref().is_some_and(|s| s.editing)
            || self.resp_view.input.is_some()
            || self.resp_view.filter_input.is_some()
            || self.resp_form.is_some()
            || self.popup.is_some();
        let chord = self.g_pending || self.tree.z_pending || self.yank_pending || self.dd_pending;
        !typing && !chord
    }

    /// `Tab` / `S-Tab` switch the sub-tabs of the request / response pane.
    fn claims_tab_key(&self) -> bool {
        matches!(self.focused, Pane::Request | Pane::Response) && self.ws_session.is_none()
    }

    fn claims_digit_key(&self, _c: char) -> bool {
        // The response body is a vim viewer: digits are counts.
        self.resp_viewer_focused()
    }

    fn claims_help_key(&self) -> bool {
        // ... and `?` searches back (F1 / `<leader> ?` still help).
        self.resp_viewer_focused()
    }

    /// The request strip, for the next session in this directory.
    fn checkpoint(&mut self) {
        self.save_strip();
    }

    /// `g` pending: its second keys for the shell's which-key sheet.
    fn which_key(&self) -> Option<kludge_tab_api::WhichKeySheet> {
        if self.tree.z_pending {
            return Some(kludge_tab_api::WhichKeySheet {
                level: "http/z".into(),
                title: "z  tree folds".into(),
                footer: "Esc  cancel".into(),
                entries: kludge_tab_api::which_key_rows(Z_CHORDS, &[], &["z"]),
                pin: false,
            });
        }
        if self.yank_pending {
            return Some(kludge_tab_api::WhichKeySheet {
                level: "http/y".into(),
                title: "y  copy".into(),
                footer: "Esc  cancel".into(),
                entries: kludge_tab_api::which_key_rows(Y_CHORDS, &[], &["y"]),
                pin: false,
            });
        }
        if !self.g_pending {
            return None;
        }
        Some(kludge_tab_api::WhichKeySheet {
            level: "http/g".into(),
            title: "g  http".into(),
            footer: "Esc  cancel".into(),
            entries: kludge_tab_api::which_key_rows(G_CHORDS, &[], &["g"]),
            pin: false,
        })
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    /// The session's active profile moved (or the session just started):
    /// re-resolve it, and re-read the profiles off-thread on the next
    /// `poll` - which runs only while this tab is in front, so a session
    /// that never opens HTTP never reads them.
    fn profile_changed(&mut self, name: &str) {
        self.app_profile = name.to_string();
        if self.http_override.is_none() {
            self.env_active = name.to_string();
        }
        self.env_ready = true;
        self.resolve_active_env();
        self.env_reload_wanted = true;
    }

    /// ` http:<name>` for the tab bar while the HTTP profile differs from
    /// the app profile.
    fn profile_note(&self) -> Option<String> {
        (self.env_active != self.app_profile).then(|| format!("http:{}", self.env_active))
    }

    /// The palette's "Set HTTP profile...": the shell's picker pins one.
    fn profile_pin_label(&self) -> Option<&'static str> {
        Some("HTTP")
    }

    /// `pin:<p>` / `request:<path>` (`kludge --tab http --request <path>
    /// --profile <p>`): `open_target.rs`.
    fn open_target(&mut self, target: &str) {
        self.open_by_target(target);
    }

    /// The picker's pin: what `s` in the Profiles view does.
    fn pin_profile(&mut self, name: &str) {
        let name = kludge_storage::normalize_profile_name(name);
        self.set_http_profile(Some(name.clone()));
        self.set_status(
            format!(
                "http:{name} for {{{{KEY}}}} here | app stays profile:{} (= in Profiles follows)",
                self.app_profile
            ),
            StatusKind::Info,
        );
    }

    /// `[http] watch_linked` may have changed.
    /// `[http] tree_start` applies once, at the first call (app.rs calls it
    /// right after construction).
    fn config_changed(&mut self, config: &Arc<kludge_config::Config>) {
        self.tree.watch_linked = config.http.watch_linked;
        self.history_body_kb = config.http.history_body_kb;
        self.apply_tree_start(config.http.tree_start);
        self.providers_config(&config.http.providers);
    }


    /// Merge send / OAuth / WebSocket results here, every loop — never
    /// in `render`, so a response landing while the window is idle still
    /// arrives and asks for a draw.
    fn poll(&mut self) -> bool {
        // Before the drains: a fetch bumps the generation before its
        // result is sent, so the memo it fills must not be dropped after.
        let tokens = self.sync_token_generation();
        let send = self.drain_send();
        let oauth = self.drain_oauth() | self.drain_preset() | tokens;
        let ws = self.drain_ws();
        let env = self.merge_envs();
        // After the send / `f` drains (their outcome fills the memo
        // itself) and after the profile merge (the cache key is the
        // resolved profile's, so the poll where the profile lands is the
        // first that can fill it): the request's preset expiry from the
        // shared cache when this session has not seen it - once per key
        // per token generation.
        let oauth = self.fill_preset_memo() | oauth;
        let prof = self.drain_prof_io();
        let tree = self.drain_tree();
        if tree {
            self.sync_coll_vars();
        }
        let saved = self.drain_resp_io();
        self.maybe_prune_tokens();
        let others = self.drain_background_sends();
        let run = self.drain_run();
        let tools =
            self.drain_resp_tools() | self.poll_providers() | self.poll_entries_picker();
        let tick = self.stream_tick() || self.run_tick();
        self.save_strip_if_quiet();
        // Another session (or the Settings tab, or a CLI import through
        // the server) wrote a profile: re-read. Nothing loads before the
        // shell has named this session's profile.
        if self.env_ready
            && (self.env_reload_wanted || kludge_storage::env_generation() != self.env_gen)
        {
            self.refresh_envs();
        }
        send || oauth || ws || env || prof || tree || saved || others || run || tools || tick
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        // Allocate the footer row whenever it has anything to say.
        // The `{{var}}` hover hint is part of that — without this
        // check the layout reserves no row when the user is editing
        // a URL with their cursor inside `{{var}}` and no status is
        // set, so `render_footer`'s hint branch never runs.
        let footer_visible =
            self.prompt.is_some() || self.status.is_some() || self.current_var_hover().is_some();
        let (body, footer) = if footer_visible {
            let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(area);
            (v[0], Some(v[1]))
        } else {
            (area, None)
        };

        // `f`: the response takes the whole tab (status line + pane).
        if self.resp_view.full && self.runner.view.is_some() {
            self.render_runs(frame, body);
        } else if self.resp_view.full {
            let v = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(body);
            self.render_response_status(frame, v[0]);
            self.render_response_pane(frame, v[1]);
        } else {
            let cols =
                Layout::horizontal([Constraint::Percentage(25), Constraint::Fill(1)]).split(body);

            self.render_sidebar(frame, cols[0]);
            let right_area = cols[1];

            let right = Layout::vertical([
                Constraint::Length(1), // request tabs
                Constraint::Length(3), // URL bar
                Constraint::Fill(1),   // request pane
                Constraint::Length(1), // response status
                Constraint::Fill(1),   // response pane
            ])
            .split(cols[1]);

            self.render_strip(frame, right[0]);
            self.render_url_bar(frame, right[1]);
            if self.runner.view.is_some() {
                // A run's table in place of the request and response panes.
                let r = Rect {
                    height: right[4].bottom().saturating_sub(right[2].y),
                    ..right[2]
                };
                self.render_runs(frame, r);
            } else if self.body_edit.is_some() {
                // A multi-line field in the vim buffer, the size of the
                // request pane.
                self.render_body_edit(frame, right[2]);
            } else {
                self.render_request_pane(frame, right[2]);
            }
            if self.runner.view.is_none() {
                self.render_response_status(frame, right[3]);
                self.render_response_pane(frame, right[4]);
            }
            // `R` in the Profiles view: the raw `.env` buffer over the
            // request / response panes (not an overlay: no popup clear).
            if let Some((buffer, _)) = self.prof_raw.as_mut() {
                buffer.render_with_focus(frame, right_area, true);
            }
        }

        if let Some(footer_area) = footer {
            self.render_footer(frame, footer_area);
        }

        if self.history_open {
            self.render_history_overlay(frame, area);
        }
        // The profile grid's forms and confirms, centred on the tab.
        if let Some(g) = &self.prof_grid {
            g.render_popup(frame, area);
        }
        self.render_coll_vars_popup(frame, area);
        self.render_tree_popup(frame, area);
        self.render_resp_form(frame, area);
        self.render_popup_pass2(frame, area);
    }

    fn handle_event(&mut self, event: &Event) {
        self.open_note = false;
        if self.prompt.is_none() && self.edit_target.is_none() {
            self.status = None;
        }
        // Bracketed paste: the terminal hands us the whole pasted
        // string at once. Insert it at the active edit cursor —
        // works for URL / body / headers / params / auth fields.
        // Outside edit mode, pastes are silently dropped (a feature:
        // a stray paste in browse mode won't disturb the cursor).
        self.strip_touched = Some(Instant::now());
        if let Event::Paste(text) = event {
            if let Some((buffer, _)) = self.prof_raw.as_mut() {
                buffer.handle_event(event);
                return;
            }
            // Into the body / script editor, lines intact.
            if self.body_edit.is_some() {
                self.body_edit_event(event);
                return;
            }
            if let Some(f) = self.resp_form.as_mut() {
                f.paste(text);
                return;
            }
            if self.popup_paste(text) {
                return;
            }
            if let Some(q) = self.resp_view.input.as_mut() {
                q.push_str(&kludge_tab_api::paste_line(text));
                return;
            }
            if let Some(q) = self.resp_view.filter_input.as_mut() {
                q.push_str(&kludge_tab_api::paste_line(text));
                return;
            }
            if let Some(ws) = self.ws_session.as_mut().filter(|s| s.editing) {
                ws.input.push_str(&kludge_tab_api::paste_line(text));
                return;
            }
            // The providers `/` filter being typed.
            if let Some(q) = self.providers.query.as_mut() {
                q.push_str(&kludge_tab_api::paste_line(text));
                self.providers.refilter();
                return;
            }
            // The name prompts (new request / collection / env).
            if let Some(
                Prompt::NewRequest(buf) | Prompt::NewCollection(buf) | Prompt::NewEnv(buf),
            ) = self.prompt.as_mut()
            {
                buf.push_str(&kludge_tab_api::paste_line(text));
                return;
            }
            if self.profiles_paste(text) {
                return;
            }
            if self.tree_paste(text) || self.coll_vars_paste(text) {
                return;
            }
            self.insert_pasted_text(text);
            return;
        }
        self.handle_key(event);
        self.sync_coll_vars();
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.popup.is_some() {
            return self.popup_hints();
        }
        if self.history_open {
            return kludge_tab_api::here_hints(HTTP_HISTORY_HERE);
        }
        if self.providers_typing() && self.prompt.is_none() {
            return providers::HTTP_PROVIDERS_FILTER_HINTS.to_vec();
        }
        if self.prompt.is_some() {
            return match self.prompt.as_ref().unwrap() {
                Prompt::Run(_) => vec![("y", "run"), ("o", "options"), ("n/Esc", "cancel")],
                Prompt::TreeDelete(_) | Prompt::CloseTab | Prompt::ClearJar => {
                    vec![("y/n", "confirm/cancel")]
                }
                Prompt::ProviderDelete(_) => vec![("y", "delete"), ("any other key", "cancel")],
                _ => vec![("Enter", "submit"), ("Esc", "cancel")],
            };
        }
        if self.body_edit.is_some() {
            return vec![
                (":w", "apply"),
                (":wq", "apply + close"),
                ("=", "format JSON"),
                ("q/Esc", "close (clean)"),
                (":q!", "discard"),
            ];
        }
        if self.resp_view.input.is_some() {
            return vec![("Enter", "search"), ("Esc", "cancel")];
        }
        if let Some(t) = self.edit_target {
            return match t {
                EditTarget::Url
                | EditTarget::BodyContentType
                | EditTarget::AuthBearer
                | EditTarget::AuthBasicUsername
                | EditTarget::AuthBasicPassword
                | EditTarget::AuthApiKeyName
                | EditTarget::AuthApiKeyValue
                | EditTarget::AuthExtra(_) => {
                    vec![("Esc/Enter", "stop"), ("type", "input")]
                }
                EditTarget::Body
                | EditTarget::BodyVariables
                | EditTarget::PreScript
                | EditTarget::PostScript => {
                    vec![("Esc", "stop"), ("Enter", "newline"), ("type", "input")]
                }
                EditTarget::KvCell { .. } => vec![
                    ("Esc/Enter", "stop"),
                    ("Tab", "swap k/v"),
                    ("type", "input"),
                ],
                EditTarget::MultipartCell { .. } => vec![
                    ("Esc/Enter", "stop"),
                    ("Tab", "next column"),
                    ("type", "input"),
                ],
                EditTarget::SettingsTimeout | EditTarget::SettingsMaxRedirects => vec![
                    ("Esc/Enter", "stop"),
                    ("digits", "input"),
                    ("Bksp", "del digit"),
                ],
                EditTarget::OAuth(_) => vec![("Esc/Enter", "stop"), ("type", "input")],
                EditTarget::Asserts
                | EditTarget::TestsScript
                | EditTarget::Vars
                | EditTarget::Docs
                | EditTarget::Inherited => vec![("Esc", "stop")],
            };
        }
        let mut v = HTTP_GLOBAL_HINTS.to_vec();
        match self.focused {
            Pane::Sidebar if self.side_view == SideView::Cookies => {
                v.extend(kludge_tab_api::here_hints(HTTP_COOKIES_HERE));
            }
            Pane::Sidebar if self.side_view == SideView::Profiles => {
                v.push(("H/L", "views: collections/profiles/cookies"));
                v.push(("j/k", "nav"));
                v.push(("Enter", "app profile"));
                v.push(("s", "http only (pin)"));
                v.push(("=", "http follows app"));
                v.push(("n", "new profile"));
                v.push(("l", "edit vars"));
                v.push(("Esc", "collections"));
                v.push(("w", "save"));
            }
            Pane::Sidebar if self.coll_vars_focused() => {
                v.push(("a/Enter/d", "add/edit/del var"));
                v.push(("y/p", "yank/paste"));
                v.push(("w/r", "save/revert"));
                v.push(("h/Esc", "back to the tree"));
            }
            Pane::Sidebar => {
                v.push(("H/L", "views: collections/profiles/cookies"));
                v.push(("C", "cookie jar"));
                v.push(("j/k", "nav"));
                v.push(("Enter/o/l", "open (l/o fold a folder)"));
                v.push(("h", "fold / parent"));
                v.push(("n/N", "+req/+folder"));
                v.push(("c/r/m/d", "clone/rename/move/del"));
                v.push(("J/K", "reorder"));
                v.push(("y/p", "yank/paste req"));
                v.push(("I/X", "import (curl or file) / export (format picker)"));
                v.push(("R", "refresh linked"));
                v.push(("v", "collection vars"));
                v.push(("Enter", "run folder/collection"));
                v.push(("e", "inherited settings"));
            }
            Pane::Url => {
                v.push(("h/l", "method/url"));
                v.push(("j", "request pane"));
                v.push(("m/M", "method"));
                v.push(("e/Enter", "edit (method: next)"));
                v.push(("w", "send with auth... (this send only)"));
                v.push(entries_picker::ENTRIES_KEY_HERE);
                v.push(IMPORT_CURL_KEY_HERE);
            }
            Pane::Request => {
                v.push(("h/l Tab/H/L", "section"));
                v.push(("k (top)", "URL bar"));
                v.push(("w", "send with auth... (this send only)"));
                v.push(entries_picker::ENTRIES_KEY_HERE);
                v.push(IMPORT_CURL_KEY_HERE);
                match REQUEST_TABS[self.request_tab] {
                    "Headers" | "Params" => {
                        if REQUEST_TABS[self.request_tab] == "Headers" && self.preset_row_focus {
                            v.push(("t/Enter", "token preset: off / next"));
                            v.push(("f", "the preset token (cached while good)"));
                            v.push(("o", "clear tokens (o then f: a new one)"));
                            v.push(("j", "the headers"));
                        }
                        v.push(("j/k", "row"));
                        v.push(("Left/Right", "key/value column"));
                        v.push(("a", "add"));
                        v.push(("dd", "del"));
                        v.push(("m", "toggle"));
                        v.push(("e/Enter", "edit"));
                    }
                    "Body" => {
                        v.push(("t/T", "kind"));
                        match self.body_kind {
                            BodyKind::None => {}
                            BodyKind::Raw => {
                                v.push(("c", "Content-Type"));
                                v.push(("e/Enter", "edit body"));
                            }
                            BodyKind::Json => {
                                v.push(("e/Enter", "edit body"));
                            }
                            BodyKind::Form => {
                                v.push(("j/k", "row"));
                                v.push(("a", "add"));
                                v.push(("dd", "del"));
                                v.push(("m", "toggle"));
                                v.push(("e/Enter", "edit"));
                            }
                            BodyKind::Multipart => {
                                v.push(("j/k", "row"));
                                v.push(("a", "add"));
                                v.push(("dd", "del"));
                                v.push(("m", "toggle"));
                                v.push(("f", "file/text"));
                                v.push(("c", "type"));
                                v.push(("e/Enter", "edit"));
                            }
                            BodyKind::GraphQL => {
                                v.push(("q/Enter", "edit query"));
                                v.push(("v", "edit variables"));
                            }
                        }
                    }
                    "Auth" => {
                        v.push(("t/T", "kind"));
                        if !matches!(self.auth.kind, AuthKind::None) {
                            v.push(("j/k", "field"));
                            v.push(("e/Enter", "edit"));
                            if matches!(self.auth.kind, AuthKind::ApiKey) {
                                v.push(("Enter", "header/query"));
                            }
                            if matches!(
                                self.auth.kind,
                                AuthKind::Digest | AuthKind::Ntlm | AuthKind::AwsV4
                            ) {
                                v.push(("t", "Digest / NTLM / AWS SigV4 in the cycle"));
                            }
                            if matches!(self.auth.kind, AuthKind::OAuth2) {
                                v.push(("Enter", "grant/preset/pkce"));
                                if self.on_auth_preset_row() {
                                    v.push(("Left/Right", "previous/next preset"));
                                }
                                v.push(("f", "fetch (a preset: cached while good)"));
                                v.push(("g", "auth url"));
                                v.push(("o", "clear (o then f: a new token)"));
                            }
                        }
                        if self.auth.kind != AuthKind::OAuth2 && self.live_preset().is_some() {
                            v.push(("f", "the preset token (cached while good)"));
                            v.push(("o", "clear tokens (o then f: a new one)"));
                        }
                    }
                    "Scripts" => {
                        v.push(("j/k", "pre/post/tests"));
                        v.push(("e/Enter", "edit"));
                        v.push(("t", "lang"));
                    }
                    "Assert" => {
                        v.push(("e/Enter", "edit checks"));
                    }
                    "Vars" => {
                        v.push(("e/Enter", "edit request vars"));
                    }
                    "Docs" => {
                        v.push(("e/Enter", "edit docs"));
                    }
                    _ => {}
                }
            }
            Pane::Response => {
                v.push(("Tab/H/L", "section"));
                v.push(("f", "full size"));
                v.push(("hjkl w b e 0 $", "vim motions"));
                v.push(("gg/G { } %", "jump"));
                v.push(("za/zM/zR", "folds"));
                v.push(("/ ? n/N", "search"));
                v.push(("v/V y yy Y yh", "copy sel/line/body/headers"));
                v.push(("o", "open in Editor"));
                v.push(("s", "save body (after a response)"));
                v.push((".", "JSON filter"));
                v.push(("x", "extract to profile var"));
                v.push(("+/D", "save example / diff against history or an example"));
                v.push(("yC", "copy as code (fetch, Python, HTTPie, Go, Rust, hurl)"));
                v.push(("Esc", "stop a stream"));
            }
        }
        v
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let env_name = self
            .active_env
            .and_then(|i| self.envs.get(i))
            .map(|e| e.name.clone())
            .unwrap_or_else(|| "(none)".into());

        let current_label = self
            .current
            .and_then(|r| match r {
                SidebarRef::Request { col, req } => Some(format!(
                    "{}/{}",
                    self.collections.get(col)?.name,
                    self.collections[col].requests.get(req)?.name
                )),
                _ => None,
            })
            .unwrap_or_else(|| "(unsaved)".into());

        // A chat turn carries this to an agent: masked as `kl http show` /
        // `history show` mask (`chat_masked_*`).
        let url = headless::chat_masked_url(&self.url);
        let summary = format!(
            "HTTP | {} {} | req: {} | profile: {}",
            METHODS[self.method_idx],
            if url.is_empty() { "(no url)" } else { url.as_str() },
            current_label,
            env_name
        );

        let req_summary = serde_json::json!({
            "method": METHODS[self.method_idx],
            "url": url,
            "headers": self.headers.iter().filter(|h| h.enabled).map(|h| (h.key.clone(), providers::cut(&headless::chat_masked_header(&h.key, &h.value), 512))).collect::<Vec<_>>(),
            "params": self.params.iter().filter(|p| p.enabled).map(|p| (p.key.clone(), headless::chat_masked_param(&p.key, &p.value))).collect::<Vec<_>>(),
            "body": headless::masked_body(&self.body).0,
            "profile": env_name,
        });

        let mut attachments = vec![Attachment::Json {
            label: "current request".into(),
            value: req_summary,
        }];

        if let ResponseState::Done(d) = &self.response {
            attachments.push(Attachment::Json {
                label: "last response (truncated to summary)".into(),
                value: serde_json::json!({
                    "status": d.status,
                    "elapsed_ms": d.elapsed_ms,
                    "size_bytes": d.size_bytes,
                    "headers": d.headers.iter().map(|(k, v)| (k.clone(), headless::chat_masked_header(k, v))).collect::<Vec<_>>(),
                }),
            });
        }

        Some(ChatContext {
            kind: "http",
            summary,
            attachments,
        })
    }

    /// The focused area / state's keys, short: its own first, then the
    /// keys that work from every area. The Profiles list reads `Enter app
    /// s http-only = follow n new l edit`.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        let (_, rows) = self.here();
        match rows {
            HttpHere::Table(t) => kludge_tab_api::here_hints(t),
            HttpHere::Pane => self.pane_hints_first(),
            HttpHere::State => self.hints(),
        }
    }

    /// The `?` modal's Here section for the focused area / state.
    fn help_here(&self) -> HelpSection {
        let (title, rows) = self.here();
        match rows {
            HttpHere::Table(t) => kludge_tab_api::here_section(title, t),
            HttpHere::Pane => {
                let mut bindings = self.pane_hints_first();
                if title == REQUEST_PANE_HERE {
                    // Saving is per window until `S`: say what it shares.
                    bindings.retain(|(k, _)| *k != "S");
                    bindings.insert(0, REQUEST_SAVE_HERE);
                }
                HelpSection { title, bindings }
            }
            HttpHere::State => HelpSection {
                title,
                bindings: self.hints(),
            },
        }
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "HTTP - focus & global",
                bindings: vec![
                    (
                        "] / [",
                        "The only area keys: sidebar -> request -> response (wraps)",
                    ),
                    (
                        "arrows, h j k l",
                        "Move inside the focused area, never out of it (a field being edited keeps them)",
                    ),
                    ("gt / gT, } / {", "Next / previous request tab"),
                    (
                        "x",
                        "Close the request tab (asks when it has unsaved edits; + marks them)",
                    ),
                    ("gg", "What g did before (top); g is now a prefix"),
                    ("s", "Send request"),
                    (
                        "w",
                        "Send with auth... (URL bar / request pane): as saved, a token preset, or a pasted token - this send only, nothing saved",
                    ),
                    ("S", "Save current request"),
                    ("A", "New collection"),
                    (
                        "v",
                        "New profile, made this session's app profile (in the Collections sidebar: the collection's vars)",
                    ),
                    ("E", "Focus the sidebar's Profiles view"),
                    (
                        "I",
                        "Import curl from the clipboard - a flow when it matches a saved request (a form: collection, name; in the Collections sidebar: a picker of the clipboard's curl or a file or folder)",
                    ),
                    ("Y", "Yank full URL to clipboard"),
                    ("yh / yp / yq / yy", "Yank host / path / query / full URL"),
                    (
                        "yc",
                        "Copy the request as a curl command (vars and secrets resolved, inherited headers and auth, profile connection keys)",
                    ),
                    (
                        "yC",
                        "Copy the request as code: a picker of fetch (JS), Python requests, HTTPie, Go net/http, Rust reqwest, hurl ({{KEY}} kept)",
                    ),
                    (
                        "paste curl",
                        "A `curl ...` pasted into the URL field fills the open request (nothing saved; I imports it instead)",
                    ),
                    (
                        "gr",
                        "The runner's results (the latest run; H / L older / newer)",
                    ),
                    (
                        "'",
                        "Request history: / search, f collection, Enter loads request + response, d / X delete / clear",
                    ),
                    ("Esc", "Stop editing / cancel prompt"),
                ],
            },
            HttpTab::providers_help(),
            HelpSection {
                title: "HTTP - sidebar",
                bindings: vec![
                    ("j / k", "Cursor up/down"),
                    ("g / G", "Top / bottom"),
                    (
                        "Enter / l / Right / o",
                        "Request: open in its request tab (focus it if open, at most 12) | Collection / folder: l / o fold, Enter runs",
                    ),
                    (
                        "h / Left",
                        "Fold the open collection / folder, else go to the row's parent",
                    ),
                    (
                        "a",
                        "Save the working request as a new one in the cursor's folder",
                    ),
                    (
                        "n / N",
                        "New request / folder in the cursor's folder (name form)",
                    ),
                    ("c", "Clone the request (name form, `<name> copy`)"),
                    ("r", "Rename the collection / folder / request"),
                    (
                        "m",
                        "Move the request to another folder or collection (picker)",
                    ),
                    (
                        "d",
                        "Delete the collection / folder / request (y to confirm)",
                    ),
                    (
                        "J / K",
                        "Move the request or folder down / up among its siblings",
                    ),
                    (
                        "y / p",
                        "Yank the request / paste it at the cursor (any collection)",
                    ),
                    (
                        "I",
                        "Import: a picker of the clipboard's curl (a flow when it matches a saved request) or a file or folder - Bruno, Postman v2.1, OpenAPI 3, Insomnia v4, HAR 1.2, curl (path; link y/n)",
                    ),
                    (
                        "X",
                        "Export the collection: a picker of Bruno folder / Postman v2.1 / OpenAPI 3 / hurl, then the path",
                    ),
                    ("C", "The HTTP profile's cookie jar (the Cookies view)"),
                    (
                        "R",
                        "Re-read a linked collection's folder (refreshed: +added ~updated -removed)",
                    ),
                    (
                        "v",
                        "The collection's vars in the grid under the tree (w save, r revert, h back)",
                    ),
                    (
                        "H / L",
                        "Previous / next sidebar view: Collections | Profiles | Cookies",
                    ),
                    (
                        "Enter (collection / folder)",
                        "Run every request in it, in order (y runs once, o the options): pass/fail table, total time; Esc cancels",
                    ),
                    (
                        "o (run question)",
                        "Run options: iterations, a CSV / JSON data file ({{column}} vars per row), delay, bail on the first failure",
                    ),
                    ("l / o (collection / folder)", "Fold (Enter runs it now)"),
                    (
                        "e (collection / folder)",
                        "Edit what its requests inherit - auth, headers, vars - as .bru text (:w saves)",
                    ),
                ],
            },
            HelpSection {
                title: "HTTP - runner",
                bindings: vec![
                    ("j / k, g / G", "Move between the steps"),
                    ("Enter", "Open the step's request in its tab"),
                    (
                        "H / L",
                        "Older / newer run (the last 20 are kept this session)",
                    ),
                    ("Esc", "Cancel the run while it goes; else close"),
                    ("s", "Save the report: JUnit XML (.xml) or JSON (.json)"),
                    ("q", "Close (a run keeps going; gr reopens)"),
                    (
                        "pass",
                        "A response and every check passed; with no checks, a status below 400",
                    ),
                ],
            },
            HelpSection {
                title: "HTTP - cookies",
                bindings: kludge_tab_api::here_section("", HTTP_COOKIES_HERE).bindings,
            },
            HelpSection {
                title: "HTTP - history",
                bindings: kludge_tab_api::here_section("", HTTP_HISTORY_HERE).bindings,
            },
            HelpSection {
                title: "HTTP - response diff",
                bindings: kludge_tab_api::here_section("", HTTP_DIFF_HERE).bindings,
            },
            HelpSection {
                title: "HTTP - entries",
                bindings: std::iter::once((
                    "n",
                    "Open the entries of the request in front (URL bar / request pane)",
                ))
                .chain(
                    kludge_tab_api::here_section("", entries_picker::HTTP_ENTRIES_HERE).bindings,
                )
                .collect(),
            },
            HelpSection {
                title: "HTTP - sidebar profiles",
                bindings: {
                    let mut b: Vec<(&'static str, &'static str)> = vec![
                        (
                            "j / k",
                            "(list) Move between profiles (@ = app profile, * = HTTP-only pin)",
                        ),
                        (
                            "Enter",
                            "(list) Set the app profile (tab bar profile:<name>, spawned env); HTTP follows unless pinned",
                        ),
                        (
                            "s",
                            "(list) Pin the HTTP profile only ({{KEY}}, cookies; marked *)",
                        ),
                        ("=", "(list) The HTTP profile follows the app profile again"),
                        ("Esc", "(list) Back to the Collections view"),
                        ("] / [", "Leave the sidebar, like any area"),
                        (
                            "l / Right",
                            "(list) Edit the profile's vars in the grid below",
                        ),
                        ("n", "(list) New profile"),
                        ("h / Left", "(grid) Back to the list"),
                        ("w", "Save the profile's edits (history kept)"),
                        ("r", "Revert unsaved edits"),
                        (
                            "R",
                            "Raw .env text (# [http] / # [env]); :w parses and saves",
                        ),
                    ];
                    b.extend(kludge_tab_api::profile_grid::HELP.iter().copied());
                    b
                },
            },
            HelpSection {
                title: "HTTP - URL bar",
                bindings: vec![
                    ("h / l, Left / Right", "Focus method / URL"),
                    ("j", "Down to the request pane (k at its top comes back)"),
                    ("m / Enter (method)", "Cycle method forward"),
                    ("M", "Cycle method back"),
                    ("e / Enter", "Edit URL"),
                ],
            },
            HelpSection {
                title: "HTTP - request pane",
                bindings: vec![
                    (
                        "h / l, Left / Right, Tab / S-Tab, H / L",
                        "Previous / next request sub-tab",
                    ),
                    ("k / Up (at the top)", "Up to the URL bar"),
                    (
                        "(KV) Left / Right",
                        "Key / value column (past either one: the sub-tab)",
                    ),
                    ("(KV) j/k", "Move row"),
                    ("(KV) a", "Add row"),
                    ("(KV) dd", "Delete row"),
                    ("(KV) m", "Toggle enabled"),
                    ("(KV) e / Enter", "Edit the cell under the column cursor"),
                    ("(KV-edit) Tab", "Swap key <-> value"),
                    ("(KV-edit) Esc / Enter", "Commit & stop"),
                    ("(Body) t / T", "Cycle kind: None / Raw / JSON / Form / Multipart"),
                    ("(Body Raw) c", "Edit Content-Type"),
                    (
                        "(Body Raw/JSON/GraphQL) e / Enter",
                        "Edit the body in the vim buffer (grammar by content type)",
                    ),
                    (
                        "(body editor) :w / :wq",
                        "Apply to the request (JSON checked: position of the first error, still saved)",
                    ),
                    (
                        "(body editor) =",
                        "Re-indent JSON at 2 spaces (key order kept)",
                    ),
                    ("(body editor) q / Esc / :q!", "Close when clean / discard"),
                    ("(Body Form) a / dd / m / e / Enter", "KV editor (m: enabled)"),
                    ("(Body Multipart) a / dd / m / e / Enter", "Part editor (m: enabled)"),
                    ("(Body Multipart) f", "Toggle file / text"),
                    ("(Body Multipart) c", "Edit Content-Type"),
                    (
                        "(Auth) t / T",
                        "Cycle kind: None / Inherit / Bearer / Basic / API key / OAuth 2.0 / Digest / NTLM / AWS SigV4",
                    ),
                    (
                        "(Auth Digest)",
                        "Username / password; a 401 Digest challenge (MD5 or SHA-256, qop=auth) is answered once",
                    ),
                    (
                        "(Auth NTLM)",
                        "Username / password / domain (or DOMAIN\\user): the NTLMv2 handshake on the send",
                    ),
                    (
                        "(Auth AWS SigV4)",
                        "Access key, secret key, session token, region, service: the request is signed after its headers and body",
                    ),
                    ("(Auth) j / k", "Move between fields"),
                    ("(Auth) e / Enter", "Edit focused field"),
                    ("(Auth API key) Enter", "Toggle Header / Query placement (on its row)"),
                    ("(Auth OAuth) Enter", "Cycle grant / preset, toggle PKCE (on its row)"),
                    ("(Auth Preset token) Left / Right", "Previous / next token preset (on its row)"),
                    ("(Headers token preset row) t / Enter", "Token preset: off / next"),
                    (
                        "(Headers token preset row) f",
                        "The preset's token: the cached one while it is good, else a new one",
                    ),
                    (
                        "(Headers token preset row) o",
                        "Clear the cached tokens; o then f fetches a new one",
                    ),
                    ("(Settings) t / Enter", "Toggle Follow redirects (on its row)"),
                    (
                        "(Auth OAuth) f",
                        "Fetch token (any grant); with a preset: its cached token while it is good, else a new one",
                    ),
                    ("(Auth OAuth) g", "Generate auth URL -> clipboard (AuthCode)"),
                    (
                        "(Auth OAuth) o",
                        "Clear stored access / refresh tokens (and the preset's cached one; o then f fetches a new one)",
                    ),
                    ("(Scripts) j/k", "Switch pre / post"),
                    (
                        "(Scripts) e / Enter",
                        "Edit focused script in the vim buffer (js / py grammar)",
                    ),
                    ("(Scripts) t", "Toggle js / python"),
                    (
                        "(Assert) e / Enter",
                        "Edit the checks, one per line: status == 200, time < 500ms, body.items[0].id exists, headers.x-id matches ^\\d+$",
                    ),
                    (
                        "(Assert) grammar",
                        "subject op [value] | subjects: status time size body body.path headers.<name> | ops: == != < <= > >= contains !contains matches !matches exists !exists",
                    ),
                    (
                        "(Auth) Inherit",
                        "Use the folder's auth, else the collection's (shown dimmed, from <folder>)",
                    ),
                    (
                        "(Headers) dimmed rows",
                        "Inherited from the folder / collection (from <folder>); a header of the same name here wins",
                    ),
                    (
                        "(Settings) profile keys",
                        "_timeout_ms _redirects _proxy _tls_verify in the profile's http part override these; the sub-tab says what is in force",
                    ),
                    (
                        "(Settings) TLS keys",
                        "_client_cert (PEM, cert + key) / _client_key / _ca_cert (PEM roots) in the profile's http part: mutual TLS and a private CA",
                    ),
                ],
            },
            HelpSection {
                title: "HTTP - response pane",
                bindings: vec![
                    ("Tab / S-Tab, H / L", "Body | Headers | Cookies | Logs"),
                    ("h / l, Left / Right", "Scroll the body sideways"),
                    ("f", "Full size (f / q / Esc back)"),
                    ("j / k, PgDn / PgUp, gg / G", "Move / scroll the body"),
                    ("za / zo / zc", "Toggle / open / close the JSON fold here"),
                    ("zM / zR", "Close / open every fold"),
                    ("zh / zl", "Scroll left / right"),
                    (
                        "/",
                        "Search the whole body (smart case), count in the title",
                    ),
                    ("n / N", "Next / previous match"),
                    (
                        "h j k l w b e W B E 0 ^ $ gg G { } % PgUp PgDn zz",
                        "vim motions over the body (read-only), with counts",
                    ),
                    ("? / N", "Search backward"),
                    (
                        "v / V",
                        "Select characters / lines (y copies them, Esc clears)",
                    ),
                    (
                        "yy",
                        "Copy the line (a closed fold: the whole block); y + a motion",
                    ),
                    ("yh / yc", "Copy the headers / the request as curl"),
                    ("Y", "Copy the body"),
                    ("o", "Open the body in the Editor tab as a scratch buffer"),
                    (
                        "s",
                        "Save the body to a new file (path form; send is s elsewhere)",
                    ),
                    (
                        ".",
                        "JSON filter line: .data.items[0] narrows the view (. or Esc: the whole body)",
                    ),
                    (
                        "x",
                        "Extract the JSON value on the line into a profile var (key, value, http/env)",
                    ),
                    ("+", "Save the response as a named example on the request"),
                    (
                        "D",
                        "Diff the response against the newest example (n/N hunk, < / > example, D/q back)",
                    ),
                    (
                        "Esc (streaming)",
                        "Stop a chunked / SSE body; what arrived stays",
                    ),
                ],
            },
            HelpSection {
                title: "HTTP - variables",
                bindings: vec![
                    (
                        "{{name}}",
                        "Substituted in URL/headers/params/body before send",
                    ),
                    (
                        "{{name}} order",
                        "collection vars < folder vars (outer to inner) < `shared` profile < active profile; http part before env",
                    ),
                    (
                        "Collection vars",
                        "v in the Collections sidebar: the grid under the tree (a / Enter / d / w)",
                    ),
                    (
                        "Profiles",
                        "The sidebar's Profiles view (E, or H/L in the sidebar); shared with Settings",
                    ),
                ],
            },
            HelpSection {
                title: "HTTP - pre/post scripts",
                bindings: vec![
                    ("Lang", "js: needs `node` | python: needs `python3`"),
                    ("Context", "$KLUDGE_CTX = JSON {phase, request, env[, response]}"),
                    ("Mutations", "stdout JSON: set_vars/set_headers/set_url/set_method/set_body"),
                    ("Logs", "Captured stdout/stderr appear in response Logs sub-tab"),
                    (
                        "External",
                        "No embedded engine: node / python3 from $PATH, with the profile's env part in their environment",
                    ),
                ],
            },
        ]
    }
}

impl HttpTab {
    fn render_sidebar(&mut self, frame: &mut Frame, area: Rect) {
        let (border_color, _) = pane_colors(self.focused == Pane::Sidebar);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(self.side_tabs_title(area.width))
            .border_style(Style::default().fg(border_color));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if self.side_view == SideView::Profiles {
            self.render_profiles(frame, inner);
            return;
        }
        if self.side_view == SideView::Cookies {
            self.render_cookies(frame, inner);
            return;
        }
        let inner = self.render_providers(frame, inner);

        let vars_h = self.coll_vars_height(inner.height.saturating_sub(1));
        let split = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(vars_h),
            Constraint::Length(1),
        ])
        .split(inner);
        let list_area = split[0];
        let env_area = split[2];
        if vars_h > 0 {
            self.render_coll_vars(frame, split[1]);
        }

        let rows = self.flat_rows();
        if rows.is_empty() {
            let lines = vec![
                Line::from(Span::styled(
                    "(empty)",
                    Style::default().fg(Color::DarkGray).italic(),
                )),
                Line::raw(""),
                Line::from(Span::styled(
                    "press 'A' for new collection",
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(Span::styled(
                    "then 'a' for new request",
                    Style::default().fg(Color::DarkGray),
                )),
            ];
            frame.render_widget(Paragraph::new(lines), list_area);
        } else {
            let items: Vec<ListItem> = rows
                .iter()
                .map(|r| ListItem::new(self.row_line(*r)))
                .collect();
            let highlight = if self.focused == Pane::Sidebar && self.providers.cursor.is_none() {
                Style::default()
                    .bg(Color::LightMagenta)
                    .fg(Color::Black)
                    .bold()
            } else {
                Style::default().bg(Color::DarkGray).fg(Color::Gray)
            };
            let list = List::new(items).highlight_style(highlight);
            let mut state = ListState::default();
            state.select(Some(self.sidebar_cursor));
            frame.render_stateful_widget(list, list_area, &mut state);
        }

        let env_label = match self.active_env {
            Some(i) if i < self.envs.len() => self.envs[i].name.as_str(),
            _ if self.env_ready => "(missing)",
            _ => "(none)",
        };
        let env_line = Line::from(vec![
            Span::styled("http: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                env_label.to_string(),
                Style::default().fg(Color::LightYellow).bold(),
            ),
            Span::styled(
                "  E:profiles",
                Style::default().fg(Color::DarkGray).italic(),
            ),
        ]);
        frame.render_widget(Paragraph::new(env_line), env_area);
    }

    fn row_line(&self, row: SidebarRow) -> Line<'static> {
        match row {
            SidebarRow::Collection { col } => {
                let c = &self.collections[col];
                let arrow = if self.expanded.get(col).copied().unwrap_or(false) {
                    "- "
                } else {
                    "+ "
                };
                Line::from(vec![
                    Span::styled(arrow, Style::default().fg(Color::LightMagenta)),
                    Span::styled(
                        c.name.clone(),
                        Style::default().fg(Color::Cyan).bold(),
                    ),
                    Span::styled(
                        format!("  ({})", c.requests.len()),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::styled(
                        if c.linked_path.is_empty() {
                            ""
                        } else {
                            "  [linked]"
                        },
                        Style::default().fg(Color::LightBlue),
                    ),
                ])
            }
            SidebarRow::Folder { col, folder } => {
                let c = &self.collections[col];
                let f = &c.folders[folder];
                let open = !self.tree.collapsed.contains(&(c.name.clone(), f.clone()));
                let inside = format!("{f}/");
                let n = c
                    .requests
                    .iter()
                    .filter(|r| r.folder == *f || r.folder.starts_with(&inside))
                    .count();
                let leaf = f.rsplit('/').next().unwrap_or(f);
                Line::from(vec![
                    Span::raw("  ".repeat(self.row_depth(row))),
                    Span::styled(
                        if open { "- " } else { "+ " },
                        Style::default().fg(Color::LightMagenta),
                    ),
                    Span::styled(
                        format!("{leaf}/"),
                        Style::default().fg(Color::LightBlue).bold(),
                    ),
                    Span::styled(format!("  ({n})"), Style::default().fg(Color::DarkGray)),
                ])
            }
            SidebarRow::Request { col, req } => {
                let r = &self.collections[col].requests[req];
                let is_current =
                    self.current == Some(SidebarRef::Request { col, req });
                let indent = "  ".repeat(self.row_depth(row).saturating_sub(1));
                let prefix = if is_current {
                    format!("{indent}  * ")
                } else {
                    format!("{indent}  > ")
                };
                let prefix_color = if is_current {
                    Color::LightGreen
                } else {
                    Color::DarkGray
                };
                let mc = method_color(&r.method);
                let mut spans = vec![
                    Span::styled(prefix, Style::default().fg(prefix_color)),
                    Span::styled(
                        format!("{:<6}", r.method),
                        Style::default().fg(mc).bold(),
                    ),
                    Span::raw(" "),
                    Span::styled(r.name.clone(), Style::default().fg(Color::LightCyan)),
                ];
                if is_current && self.dirty {
                    spans.push(Span::styled(
                        " [+]",
                        Style::default().fg(Color::LightYellow),
                    ));
                }
                Line::from(spans)
            }
        }
    }

    fn render_url_bar(&self, frame: &mut Frame, area: Rect) {
        let (border_color, _) = pane_colors(self.focused == Pane::Url);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        let method = METHODS[self.method_idx];
        let method_focused = self.focused == Pane::Url && self.url_field == UrlField::Method;
        let url_focused = self.focused == Pane::Url && self.url_field == UrlField::Url;
        let editing_url = self.edit_target == Some(EditTarget::Url);

        let mc = method_color(method);
        let method_style = if method_focused {
            Style::default().fg(Color::Black).bg(mc).bold()
        } else {
            Style::default().fg(mc).bold()
        };
        let url_style = if url_focused {
            Style::default().fg(Color::LightCyan).bold()
        } else {
            Style::default().fg(Color::Gray)
        };

        let mut spans = vec![
            Span::styled(format!(" {} ", method), method_style),
            Span::styled(" v  ", Style::default().fg(Color::DarkGray)),
        ];
        if self.url.is_empty() && !editing_url {
            spans.push(Span::styled(
                "(no url - Enter to edit)",
                Style::default().fg(Color::DarkGray).italic(),
            ));
        } else if editing_url {
            spans.extend(edit_spans(&self.url, self.edit_cursor, url_style));
        } else {
            spans.push(Span::styled(self.url.clone(), url_style));
        }
        let line = Line::from(spans);
        let inner = block.inner(area);
        frame.render_widget(Paragraph::new(line.clone()).block(block), area);
        kludge_tab_api::place_cursor_at_mark(frame, inner, &[line], false);
    }

    /// The request pane's title while the active tab has unsaved edits:
    /// they live in this window only until `S`.
    fn unsaved_note(&self) -> Option<&'static str> {
        if self.elsewhere {
            Some(ELSEWHERE_TITLE)
        } else if self.dirty {
            Some(UNSAVED_TITLE)
        } else {
            None
        }
    }

    fn render_request_pane(&self, frame: &mut Frame, area: Rect) {
        let (border_color, _) = pane_colors(self.focused == Pane::Request);
        let v = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        let titles: Vec<Line> = REQUEST_TABS.iter().map(|t| Line::from(*t)).collect();
        let tabs = Tabs::new(titles)
            .select(self.request_tab)
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(Style::default().fg(Color::LightMagenta).bold());
        frame.render_widget(tabs, v[0]);

        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));
        if let Some(note) = self.unsaved_note() {
            block = block.title(Span::styled(note, Style::default().fg(Color::LightYellow)));
        }

        match REQUEST_TABS[self.request_tab] {
            "Scripts" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_scripts(frame, inner);
            }
            "Body" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_body(frame, inner);
            }
            "Auth" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_auth(frame, inner);
            }
            "Headers" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                if self.preset_row_visible() {
                    let rows =
                        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(inner);
                    frame.render_widget(Paragraph::new(self.preset_header_line()), rows[0]);
                    self.render_kv_table(frame, rows[1], KvWhich::Headers);
                } else {
                    self.render_kv_table(frame, inner, KvWhich::Headers);
                }
            }
            "Params" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_kv_table(frame, inner, KvWhich::Params);
            }
            "Settings" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_settings(frame, inner);
            }
            "Assert" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_asserts(frame, inner);
            }
            "Vars" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_vars(frame, inner);
            }
            "Docs" => {
                let inner = block.inner(v[1]);
                frame.render_widget(block, v[1]);
                self.render_docs(frame, inner);
            }
            _ => {}
        }
    }

    /// The Assert sub-tab: each check with the last response's result.
    fn render_asserts(&self, frame: &mut Frame, area: Rect) {
        let dim = Style::default().fg(Color::DarkGray);
        let results: &[asserts::Outcome] = match &self.response {
            ResponseState::Done(d) => &d.checks,
            _ => &[],
        };
        let (passed, total) = asserts::tally(results);
        let mut lines: Vec<Line<'static>> = vec![Line::from(vec![
            Span::styled("checks, one per line (e / Enter edits)", dim.italic()),
            Span::styled(
                if total > 0 {
                    format!("   last response: {passed}/{total} passed")
                } else {
                    String::new()
                },
                Style::default().fg(if passed < total {
                    Color::LightRed
                } else {
                    Color::LightGreen
                }),
            ),
        ])];
        if self.asserts.trim().is_empty() {
            lines.push(Line::raw(""));
            for ex in [
                "status == 200",
                "time < 500ms",
                "headers.content-type contains json",
                "body.items[0].id exists",
                "body.data.name == \"Ada\"",
                "headers.x-id matches ^\\d+$",
            ] {
                lines.push(Line::styled(format!("  e.g. {ex}"), dim));
            }
            lines.push(Line::styled(
                "  subjects: status time size body[.path] headers.<name> | ops: == != < <= > >= contains matches exists !exists",
                dim,
            ));
            lines.push(Line::styled(
                "  or Bruno's: res.status: eq 200 | res.body.id: isNumber | res.headers.x-id: matches ^\\d+$",
                dim,
            ));
        }
        for raw in self.asserts.lines() {
            let t = raw.trim();
            if t.is_empty() || t.starts_with('#') {
                lines.push(Line::styled(format!("      {raw}"), dim));
                continue;
            }
            let hit = results.iter().find(|o| o.line == t);
            let (mark, color) = match hit {
                Some(o) if o.pass => ("ok  ", Color::LightGreen),
                Some(_) => ("FAIL", Color::LightRed),
                None => ("  - ", Color::DarkGray),
            };
            let mut spans = vec![
                Span::styled(format!(" {mark} "), Style::default().fg(color).bold()),
                Span::raw(t.to_string()),
            ];
            if let Some(o) = hit.filter(|o| !o.pass) {
                spans.push(Span::styled(format!("   {}", o.detail), dim));
            }
            lines.push(Line::from(spans));
        }
        // The scripts' `test(...)` results (the Scripts sub-tab's tests
        // blocks and the folders' / collection's).
        let tests: Vec<&asserts::Outcome> = results
            .iter()
            .filter(|o| o.line.starts_with(asserts::TEST_PREFIX))
            .collect();
        if !tests.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled("script tests", dim.italic()));
            for o in tests {
                let (mark, color) = if o.pass {
                    ("ok  ", Color::LightGreen)
                } else {
                    ("FAIL", Color::LightRed)
                };
                let mut spans = vec![
                    Span::styled(format!(" {mark} "), Style::default().fg(color).bold()),
                    Span::raw(o.line[asserts::TEST_PREFIX.len()..].to_string()),
                ];
                if !o.pass {
                    spans.push(Span::styled(format!("   {}", o.detail), dim));
                }
                lines.push(Line::from(spans));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }

    fn render_kv_table(&self, frame: &mut Frame, area: Rect, which: KvWhich) {
        let pairs: &[KvPair] = match which {
            KvWhich::Headers => &self.headers,
            KvWhich::Params => &self.params,
            KvWhich::Form => &self.body_form,
        };
        let inherited = if which == KvWhich::Headers {
            self.live_inherited_headers()
        } else {
            Vec::new()
        };
        let inherited_lines = || -> Vec<Line<'static>> {
            let dim = Style::default().fg(Color::DarkGray);
            inherited
                .iter()
                .map(|(h, from)| {
                    Line::from(vec![
                        Span::styled(format!("       {:<20} ", h.key), dim),
                        Span::styled(h.value.clone(), dim),
                        Span::styled(format!("  (from {from})"), dim.italic()),
                    ])
                })
                .collect()
        };
        if pairs.is_empty() && !inherited.is_empty() {
            let mut rows = vec![
                Line::styled(
                    "(no headers of its own - 'a' adds one; these are inherited)",
                    Style::default().fg(Color::DarkGray).italic(),
                ),
                Line::raw(""),
            ];
            rows.extend(inherited_lines());
            frame.render_widget(Paragraph::new(rows).wrap(Wrap { trim: false }), area);
            return;
        }
        if pairs.is_empty() {
            let p = Paragraph::new(vec![
                Line::from(vec![
                    Span::styled(
                        "  on  ",
                        Style::default().fg(Color::DarkGray).bold(),
                    ),
                    Span::styled(
                        "key                  ",
                        Style::default().fg(Color::DarkGray).bold(),
                    ),
                    Span::styled("value", Style::default().fg(Color::DarkGray).bold()),
                ]),
                Line::raw(""),
                Line::from(Span::styled(
                    "(empty - press 'a' to add a row)",
                    Style::default().fg(Color::DarkGray).italic(),
                )),
            ]);
            frame.render_widget(p, area);
            return;
        }

        let cur = self.kv_cursor(which);
        let edit_target = self.edit_target;

        let mut rows: Vec<Line<'static>> = Vec::with_capacity(pairs.len() + 1);
        rows.push(Line::from(vec![
            Span::styled("  on  ", Style::default().fg(Color::DarkGray).bold()),
            Span::styled(
                "key                  ",
                Style::default().fg(Color::DarkGray).bold(),
            ),
            Span::styled("value", Style::default().fg(Color::DarkGray).bold()),
        ]));
        for (i, p) in pairs.iter().enumerate() {
            let selected = self.focused == Pane::Request && i == cur;
            let editing_key = edit_target
                == Some(EditTarget::KvCell {
                    which,
                    row: i,
                    column: KvColumn::Key,
                });
            let editing_val = edit_target
                == Some(EditTarget::KvCell {
                    which,
                    row: i,
                    column: KvColumn::Value,
                });
            let on_marker = if p.enabled { "[x]" } else { "[ ]" };
            let on_color = if p.enabled {
                Color::LightGreen
            } else {
                Color::DarkGray
            };
            let cursor_prefix = if selected { "> " } else { "  " };
            // The column cursor: the cell `e` / `Enter` would edit.
            let cell_on = |c: KvColumn| selected && self.kv_col == c;
            let key_style = if editing_key {
                Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
            } else if cell_on(KvColumn::Key) {
                Style::default().fg(Color::LightBlue).underlined()
            } else if !p.enabled {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default().fg(Color::LightBlue)
            };
            let val_style = if editing_val {
                Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
            } else if cell_on(KvColumn::Value) {
                Style::default().fg(Color::LightYellow).underlined()
            } else if !p.enabled {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default().fg(Color::LightYellow)
            };
            let key_text = if p.key.is_empty() && !editing_key {
                "(key)".into()
            } else {
                p.key.clone()
            };
            let val_text = if p.value.is_empty() && !editing_val {
                "(value)".into()
            } else {
                p.value.clone()
            };
            let prefix_color = if selected {
                Color::LightMagenta
            } else {
                Color::DarkGray
            };
            let mut spans = vec![
                Span::styled(
                    cursor_prefix,
                    Style::default().fg(prefix_color).bold(),
                ),
                Span::styled(
                    format!(" {} ", on_marker),
                    Style::default().fg(on_color),
                ),
                Span::raw(" "),
            ];
            if editing_key {
                spans.extend(edit_spans(&key_text, self.edit_cursor, key_style));
                let pad = 20usize.saturating_sub(key_text.chars().count());
                spans.push(Span::styled(" ".repeat(pad), key_style));
            } else {
                spans.push(Span::styled(format!("{:<20}", key_text), key_style));
            }
            spans.push(Span::raw(" "));
            if editing_val {
                spans.extend(edit_spans(&val_text, self.edit_cursor, val_style));
            } else {
                spans.push(Span::styled(val_text, val_style));
            }
            rows.push(Line::from(spans));
        }
        rows.extend(inherited_lines());

        kludge_tab_api::place_cursor_at_mark(frame, area, &rows, true);
        let p = Paragraph::new(rows).wrap(Wrap { trim: false });
        frame.render_widget(p, area);
    }

    fn render_multipart_table(&self, frame: &mut Frame, area: Rect) {
        if self.body_multipart.is_empty() {
            let p = Paragraph::new(vec![
                Line::from(vec![
                    Span::styled("  on  ", Style::default().fg(Color::DarkGray).bold()),
                    Span::styled("kind  ", Style::default().fg(Color::DarkGray).bold()),
                    Span::styled(
                        "name             ",
                        Style::default().fg(Color::DarkGray).bold(),
                    ),
                    Span::styled(
                        "value (or path)  ",
                        Style::default().fg(Color::DarkGray).bold(),
                    ),
                    Span::styled("content-type", Style::default().fg(Color::DarkGray).bold()),
                ]),
                Line::raw(""),
                Line::from(Span::styled(
                    "(empty - press 'a' to add a part | 'f' on a row toggles file/text)",
                    Style::default().fg(Color::DarkGray).italic(),
                )),
            ]);
            frame.render_widget(p, area);
            return;
        }

        let cur = self.multipart_cursor.min(self.body_multipart.len() - 1);
        let edit_target = self.edit_target;

        let mut rows: Vec<Line<'static>> = Vec::with_capacity(self.body_multipart.len() + 1);
        rows.push(Line::from(vec![
            Span::styled("  on  ", Style::default().fg(Color::DarkGray).bold()),
            Span::styled("kind  ", Style::default().fg(Color::DarkGray).bold()),
            Span::styled(
                "name             ",
                Style::default().fg(Color::DarkGray).bold(),
            ),
            Span::styled(
                "value (or path)  ",
                Style::default().fg(Color::DarkGray).bold(),
            ),
            Span::styled("content-type", Style::default().fg(Color::DarkGray).bold()),
        ]));

        for (i, r) in self.body_multipart.iter().enumerate() {
            let selected = self.focused == Pane::Request && i == cur;
            let editing_name = edit_target
                == Some(EditTarget::MultipartCell {
                    row: i,
                    column: MultipartColumn::Name,
                });
            let editing_val = edit_target
                == Some(EditTarget::MultipartCell {
                    row: i,
                    column: MultipartColumn::Value,
                });
            let editing_ct = edit_target
                == Some(EditTarget::MultipartCell {
                    row: i,
                    column: MultipartColumn::ContentType,
                });

            let on_marker = if r.enabled { "[x]" } else { "[ ]" };
            let on_color = if r.enabled {
                Color::LightGreen
            } else {
                Color::DarkGray
            };
            let kind_marker = if r.is_file { " file " } else { " text " };
            let kind_color = if r.is_file {
                Color::LightMagenta
            } else {
                Color::LightCyan
            };
            let cursor_prefix = if selected { "> " } else { "  " };
            let dim = !r.enabled;
            let edit_bg = Style::default().fg(Color::Black).bg(Color::LightGreen).bold();
            let name_style = if editing_name {
                edit_bg
            } else if dim {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default().fg(Color::LightBlue)
            };
            let val_style = if editing_val {
                edit_bg
            } else if dim {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default().fg(Color::LightYellow)
            };
            let ct_style = if editing_ct {
                edit_bg
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let name_text = if r.name.is_empty() && !editing_name {
                "(name)".into()
            } else {
                r.name.clone()
            };
            let val_text = if r.value.is_empty() && !editing_val {
                if r.is_file {
                    "(path)".into()
                } else {
                    "(value)".into()
                }
            } else {
                r.value.clone()
            };
            let ct_text = if r.content_type.is_empty() && !editing_ct {
                if r.is_file { "(auto)".into() } else { "".into() }
            } else {
                r.content_type.clone()
            };

            // A 17-cell column; while edited, the cursor's text.
            let cell = |text: &str, editing: bool, style: Style| -> Vec<Span<'static>> {
                if !editing {
                    return vec![Span::styled(format!("{:<17}", truncate(text, 17)), style)];
                }
                let shown = truncate(text, 17);
                let pad = 17usize.saturating_sub(shown.chars().count());
                let mut v = edit_spans(&shown, self.edit_cursor, style);
                v.push(Span::styled(" ".repeat(pad), style));
                v
            };
            let mut spans = vec![
                Span::raw(cursor_prefix),
                Span::styled(format!("{} ", on_marker), Style::default().fg(on_color)),
                Span::styled(
                    kind_marker.to_string(),
                    Style::default().fg(kind_color).bold(),
                ),
                Span::raw(" "),
            ];
            spans.extend(cell(&name_text, editing_name, name_style));
            spans.push(Span::raw(" "));
            spans.extend(cell(&val_text, editing_val, val_style));
            spans.push(Span::raw(" "));
            if editing_ct {
                spans.extend(edit_spans(&ct_text, self.edit_cursor, ct_style));
            } else {
                spans.push(Span::styled(ct_text, ct_style));
            }
            rows.push(Line::from(spans));
        }

        kludge_tab_api::place_cursor_at_mark(frame, area, &rows, true);
        let p = Paragraph::new(rows).wrap(Wrap { trim: false });
        frame.render_widget(p, area);
    }

    fn render_settings(&self, frame: &mut Frame, area: Rect) {
        let cur = self.settings_cursor;
        let editing = self.edit_target;
        let mark = |i: usize| if cur == i { "> " } else { "  " };
        let mut lines: Vec<Line<'static>> = Vec::new();

        let timeout_editing = editing == Some(EditTarget::SettingsTimeout);
        lines.push(Line::from(vec![
            Span::styled(
                mark(0),
                Style::default()
                    .fg(if cur == 0 { Color::LightMagenta } else { Color::DarkGray })
                    .bold(),
            ),
            Span::styled("Timeout (ms)         ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                self.timeout_ms.to_string(),
                if timeout_editing {
                    Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
                } else {
                    Style::default().fg(Color::LightYellow)
                },
            ),
            if timeout_editing {
                kludge_tab_api::cursor_mark()
            } else {
                Span::raw("")
            },
        ]));

        lines.push(Line::from(vec![
            Span::styled(
                mark(1),
                Style::default()
                    .fg(if cur == 1 { Color::LightMagenta } else { Color::DarkGray })
                    .bold(),
            ),
            Span::styled("Follow redirects     ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                if self.follow_redirects { "yes" } else { "no" },
                Style::default()
                    .fg(if self.follow_redirects {
                        Color::LightGreen
                    } else {
                        Color::LightRed
                    })
                    .bold(),
            ),
            Span::styled(
                "    (t to toggle)",
                Style::default().fg(Color::DarkGray).italic(),
            ),
        ]));

        let mr_editing = editing == Some(EditTarget::SettingsMaxRedirects);
        lines.push(Line::from(vec![
            Span::styled(
                mark(2),
                Style::default()
                    .fg(if cur == 2 { Color::LightMagenta } else { Color::DarkGray })
                    .bold(),
            ),
            Span::styled("Max redirects        ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                self.max_redirects.to_string(),
                if mr_editing {
                    Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
                } else {
                    Style::default().fg(Color::LightYellow)
                },
            ),
            if mr_editing {
                kludge_tab_api::cursor_mark()
            } else {
                Span::raw("")
            },
        ]));

        // The profile's reserved keys win over these.
        let conn = self.live_conn();
        let dim = Style::default().fg(Color::DarkGray);
        lines.push(Line::raw(""));
        if conn.from_profile.is_empty() {
            lines.push(Line::styled(
                format!(
                    "  profile keys {} (in its http part) override these",
                    conn::KEYS.join(" ")
                ),
                dim.italic(),
            ));
        } else {
            lines.push(Line::styled(
                format!(
                    "  profile {} sets: {}",
                    self.env_active,
                    conn.from_profile.join(", ")
                ),
                Style::default().fg(Color::LightCyan),
            ));
        }
        for n in &conn.notes {
            lines.push(Line::styled(
                format!("  ignored: {n}"),
                Style::default().fg(Color::LightRed),
            ));
        }

        kludge_tab_api::place_cursor_at_mark(frame, area, &lines, true);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }

    fn render_body(&self, frame: &mut Frame, area: Rect) {
        let kinds = [
            BodyKind::None,
            BodyKind::Raw,
            BodyKind::Json,
            BodyKind::Form,
            BodyKind::Multipart,
            BodyKind::GraphQL,
        ];
        let header = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        let header_line = body_kind_selector_line(self.body_kind, &kinds);
        frame.render_widget(Paragraph::new(header_line), header[0]);

        let inner = header[1];
        match self.body_kind {
            BodyKind::None => {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        "(no body) | press `t` to cycle: None -> Raw -> JSON -> Form -> Multipart -> GraphQL",
                        Style::default().fg(Color::DarkGray).italic(),
                    ))),
                    inner,
                );
            }
            BodyKind::Raw => self.render_body_raw(frame, inner),
            BodyKind::Json => self.render_body_text(frame, inner, "application/json"),
            BodyKind::Form => self.render_kv_table(frame, inner, KvWhich::Form),
            BodyKind::Multipart => self.render_multipart_table(frame, inner),
            BodyKind::GraphQL => self.render_body_graphql(frame, inner),
        }
    }

    /// Split-pane GraphQL editor: top 2/3 is the query, bottom 1/3
    /// is the variables JSON. Press `q` (or Enter) to edit the
    /// query, `v` to edit variables. On send the request is
    /// auto-forced to POST + `application/json` with body
    /// `{"query": <query>, "variables": <parsed variables>}`.
    fn render_body_graphql(&self, frame: &mut Frame, area: Rect) {
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(2),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .split(area);

        let editing_q = self.edit_target == Some(EditTarget::Body);
        let editing_v = self.edit_target == Some(EditTarget::BodyVariables);

        let header_q = Line::from(vec![
            Span::styled(
                "query ",
                if editing_q {
                    Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
                } else {
                    Style::default().fg(Color::LightCyan).bold()
                },
            ),
            Span::styled(
                "  (`q` or Enter to edit; Esc to stop)",
                Style::default().fg(Color::DarkGray).italic(),
            ),
        ]);
        frame.render_widget(Paragraph::new(header_q), chunks[0]);

        let query_lines: Vec<Line<'static>> = if self.body.is_empty() && !editing_q {
            vec![Line::from(Span::styled(
                "(empty - `q` to edit; type `query { ... }` or `mutation { ... }`)",
                Style::default().fg(Color::DarkGray).italic(),
            ))]
        } else {
            let mut ls: Vec<Line<'static>> = self
                .body
                .split('\n')
                .map(|l| Line::from(Span::raw(l.to_string())))
                .collect();
            if editing_q {
                if let Some(last) = ls.last_mut() {
                    last.spans
                        .push(Span::styled("▏", Style::default().fg(Color::LightMagenta)));
                }
            }
            ls
        };
        frame.render_widget(
            Paragraph::new(query_lines).wrap(Wrap { trim: false }),
            chunks[1],
        );

        let header_v = Line::from(vec![
            Span::styled(
                "variables (JSON) ",
                if editing_v {
                    Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
                } else {
                    Style::default().fg(Color::LightCyan).bold()
                },
            ),
            Span::styled(
                "  (`v` to edit)",
                Style::default().fg(Color::DarkGray).italic(),
            ),
        ]);
        frame.render_widget(Paragraph::new(header_v), chunks[2]);

        let var_lines: Vec<Line<'static>> = if self.body_variables.is_empty() && !editing_v {
            vec![Line::from(Span::styled(
                "(empty - `v` to edit; e.g. {\"name\": \"world\"})",
                Style::default().fg(Color::DarkGray).italic(),
            ))]
        } else {
            let mut ls: Vec<Line<'static>> = self
                .body_variables
                .split('\n')
                .map(|l| Line::from(Span::raw(l.to_string())))
                .collect();
            if editing_v {
                if let Some(last) = ls.last_mut() {
                    last.spans
                        .push(Span::styled("▏", Style::default().fg(Color::LightMagenta)));
                }
            }
            ls
        };
        frame.render_widget(
            Paragraph::new(var_lines).wrap(Wrap { trim: false }),
            chunks[3],
        );
    }

    fn render_body_raw(&self, frame: &mut Frame, area: Rect) {
        let split =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        let editing_ct = self.edit_target == Some(EditTarget::BodyContentType);
        let ct_label = if self.body_content_type.is_empty() && !editing_ct {
            "(none - `c` to set Content-Type)".to_string()
        } else {
            self.body_content_type.clone()
        };
        let ct_style = if editing_ct {
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightGreen)
                .bold()
        } else {
            Style::default().fg(Color::LightYellow)
        };
        let mut ct_spans = vec![Span::styled(
            "Content-Type: ",
            Style::default().fg(Color::DarkGray),
        )];
        if editing_ct {
            ct_spans.extend(edit_spans(&ct_label, self.edit_cursor, ct_style));
        } else {
            ct_spans.push(Span::styled(ct_label, ct_style));
        }
        let ct_line = Line::from(ct_spans);
        kludge_tab_api::place_cursor_at_mark(
            frame,
            split[0],
            std::slice::from_ref(&ct_line),
            false,
        );
        frame.render_widget(Paragraph::new(ct_line), split[0]);
        self.render_body_text(frame, split[1], "");
    }

    fn render_body_text(&self, frame: &mut Frame, area: Rect, hint: &str) {
        let editing = self.edit_target == Some(EditTarget::Body);
        let mut lines: Vec<Line<'static>> = if self.body.is_empty() && !editing {
            let placeholder = if hint.is_empty() {
                "(empty - Enter to edit, Enter inside inserts newline, Esc to stop)".to_string()
            } else {
                format!(
                    "(empty {hint} body - Enter to edit, Enter inside inserts newline)"
                )
            };
            vec![Line::from(Span::styled(
                placeholder,
                Style::default().fg(Color::DarkGray).italic(),
            ))]
        } else {
            self.body
                .split('\n')
                .map(|l| Line::from(Span::raw(l.to_string())))
                .collect()
        };
        if editing {
            if let Some(last) = lines.last_mut() {
                last.spans
                    .push(Span::styled("▏", Style::default().fg(Color::LightMagenta)));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }

    fn render_auth(&self, frame: &mut Frame, area: Rect) {
        let kinds = AUTH_KINDS;
        let header =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        let header_line = auth_kind_selector_line(self.auth.kind, &kinds, area.width as usize);
        frame.render_widget(Paragraph::new(header_line), header[0]);

        let inner = header[1];
        let cursor = self.auth_cursor;
        let editing = self.edit_target;
        let lines: Vec<Line<'static>> = match self.auth.kind {
            AuthKind::None => vec![Line::from(Span::styled(
                "(no auth) | t cycles: Inherit, Bearer, Basic, API key, OAuth 2.0, Digest, NTLM, AWS SigV4",
                Style::default().fg(Color::DarkGray).italic(),
            ))],
            AuthKind::Inherit => {
                let dim = Style::default().fg(Color::DarkGray);
                match self.live_inherited_auth() {
                    // An inherited preset replaces the auth it rides on.
                    Some((a, _))
                        if !a.preset.trim().is_empty() && self.auth.preset.trim().is_empty() =>
                    {
                        self.inherited_preset_lines()
                    }
                    Some((a, from)) => {
                        let mut v = vec![Line::from(vec![
                            Span::styled(format!("{} ", a.kind.label()), dim.bold()),
                            Span::styled(format!("(from {from})"), dim.italic()),
                        ])];
                        let show = |label: &str, value: &str, secret: bool| {
                            let value = if secret && !value.is_empty() {
                                MASK.to_string()
                            } else {
                                value.to_string()
                            };
                            Line::styled(format!("  {label:<10} {value}"), dim)
                        };
                        match a.kind {
                            AuthKind::Bearer => v.push(show(
                                "Token",
                                &a.bearer_token,
                                !a.bearer_token.contains("{{"),
                            )),
                            AuthKind::Basic => {
                                v.push(show("Username", &a.basic_username, false));
                                v.push(show("Password", &a.basic_password, true));
                            }
                            AuthKind::ApiKey => {
                                v.push(show("Key name", &a.api_key_name, false));
                                v.push(show(
                                    "Value",
                                    &a.api_key_value,
                                    !a.api_key_value.contains("{{"),
                                ));
                                v.push(show("Send in", a.api_key_in.label(), false));
                            }
                            AuthKind::Digest | AuthKind::Ntlm => {
                                v.push(show("Username", &a.basic_username, false));
                                v.push(show("Password", &a.basic_password, true));
                                if a.kind == AuthKind::Ntlm {
                                    v.push(show("Domain", &a.ntlm_domain, false));
                                }
                            }
                            AuthKind::AwsV4 => {
                                for f in AWS_FIELDS {
                                    let val = a.field(f);
                                    v.push(show(f.label(), val, f.secret() && !val.contains("{{")));
                                }
                            }
                            _ => {}
                        }
                        v
                    }
                    None => vec![Line::styled(
                        "(inherits: no folder or collection auth - e on one in the tree sets it)",
                        dim.italic(),
                    )],
                }
            }
            AuthKind::Bearer => vec![auth_field_line(
                "Token",
                &self.auth.bearer_token,
                cursor == 0,
                editing == Some(EditTarget::AuthBearer),
                false,
                self.edit_cursor,
            )],
            AuthKind::Basic => vec![
                auth_field_line(
                    "Username",
                    &self.auth.basic_username,
                    cursor == 0,
                    editing == Some(EditTarget::AuthBasicUsername),
                    false,
                    self.edit_cursor,
                ),
                auth_field_line(
                    "Password",
                    &self.auth.basic_password,
                    cursor == 1,
                    editing == Some(EditTarget::AuthBasicPassword),
                    true,
                    self.edit_cursor,
                ),
            ],
            AuthKind::ApiKey => vec![
                auth_field_line(
                    "Key name",
                    &self.auth.api_key_name,
                    cursor == 0,
                    editing == Some(EditTarget::AuthApiKeyName),
                    false,
                    self.edit_cursor,
                ),
                auth_field_line(
                    "Value",
                    &self.auth.api_key_value,
                    cursor == 1,
                    editing == Some(EditTarget::AuthApiKeyValue),
                    false,
                    self.edit_cursor,
                ),
                Line::from(vec![
                    Span::styled(
                        if cursor == 2 { "> " } else { "  " },
                        Style::default().fg(Color::LightMagenta).bold(),
                    ),
                    Span::styled("Send in    ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        self.auth.api_key_in.label().to_string(),
                        Style::default().fg(Color::LightYellow).bold(),
                    ),
                    Span::styled(
                        "    (Enter to toggle Header / Query)",
                        Style::default().fg(Color::DarkGray).italic(),
                    ),
                ]),
            ],
            AuthKind::OAuth2 => self.render_oauth_lines(cursor, editing, inner.width as usize),
            AuthKind::Digest | AuthKind::Ntlm => {
                let mut v = vec![
                    auth_field_line(
                        "Username",
                        &self.auth.basic_username,
                        cursor == 0,
                        editing == Some(EditTarget::AuthBasicUsername),
                        false,
                        self.edit_cursor,
                    ),
                    auth_field_line(
                        "Password",
                        &self.auth.basic_password,
                        cursor == 1,
                        editing == Some(EditTarget::AuthBasicPassword),
                        true,
                        self.edit_cursor,
                    ),
                ];
                let note = if self.auth.kind == AuthKind::Ntlm {
                    let f = AuthField::NtlmDomain;
                    v.push(auth_field_line(
                        f.label(),
                        self.auth.field(f),
                        cursor == 2,
                        editing == Some(EditTarget::AuthExtra(f)),
                        false,
                        self.edit_cursor,
                    ));
                    "NTLMv2: type 1 sent, the server's type 2 answered with type 3 (DOMAIN\\user works too)"
                } else {
                    "sent without credentials; a 401 Digest challenge (MD5 / SHA-256, qop=auth) is answered once"
                };
                v.push(Line::styled(
                    format!("  {note}"),
                    Style::default().fg(Color::DarkGray).italic(),
                ));
                v
            }
            AuthKind::AwsV4 => {
                let mut v: Vec<Line<'static>> = AWS_FIELDS
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        auth_field_line(
                            f.label(),
                            self.auth.field(*f),
                            cursor == i,
                            editing == Some(EditTarget::AuthExtra(*f)),
                            f.secret(),
                            self.edit_cursor,
                        )
                    })
                    .collect();
                v.push(Line::styled(
                    "  signed after the headers and body: x-amz-date, Authorization (s3: x-amz-content-sha256)",
                    Style::default().fg(Color::DarkGray).italic(),
                ));
                v
            }
        };
        let mut lines = lines;
        if !self.auth.preset.is_empty() && self.auth.kind != AuthKind::OAuth2 {
            lines.insert(
                0,
                Line::styled(
                    format!(
                        "token preset {} replaces this auth (Headers: t on Authorization cycles it)",
                        self.preset_display(&self.auth.preset)
                    ),
                    Style::default().fg(Color::LightYellow).italic(),
                ),
            );
        }
        kludge_tab_api::place_cursor_at_mark(frame, inner, &lines, true);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }

    fn render_oauth_lines(
        &self,
        cursor: usize,
        editing: Option<EditTarget>,
        width: usize,
    ) -> Vec<Line<'static>> {
        let fields = oauth_visible_fields(self.auth.oauth.grant);
        let cur = cursor.min(fields.len().saturating_sub(1));
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut own: Option<OAuth2State> = None;
        for (i, f) in fields.iter().copied().enumerate() {
            let selected = i == cur;
            let prefix = if selected { "> " } else { "  " };
            let prefix_style = Style::default().fg(Color::LightMagenta).bold();
            let label_style = Style::default().fg(Color::DarkGray);
            let label = format!("{:<14}", f.label());

            let mut spans: Vec<Span<'static>> = vec![
                Span::styled(prefix, prefix_style),
                Span::styled(label, label_style),
            ];
            match f {
                OAuthField::Grant => {
                    spans.push(Span::styled(
                        self.auth.oauth.grant.label().to_string(),
                        Style::default().fg(Color::LightYellow).bold(),
                    ));
                    spans.push(Span::styled(
                        "  (Enter to cycle)",
                        Style::default().fg(Color::DarkGray).italic(),
                    ));
                }
                OAuthField::Preset => {
                    // One line: `off` and the presets, the choice in
                    // brackets (2 + 14 columns of prefix and label).
                    spans.extend(self.preset_auth_spans(width.saturating_sub(16)));
                }
                OAuthField::Pkce => {
                    spans.push(Span::styled(
                        if self.auth.oauth.pkce { "[x]" } else { "[ ]" },
                        Style::default()
                            .fg(if self.auth.oauth.pkce {
                                Color::LightGreen
                            } else {
                                Color::DarkGray
                            })
                            .bold(),
                    ));
                    spans.push(Span::styled(
                        "  (Enter to toggle)",
                        Style::default().fg(Color::DarkGray).italic(),
                    ));
                }
                OAuthField::AccessToken | OAuthField::RefreshToken => {
                    // Another profile's user's tokens are not shown as
                    // this one's (`oauth::own_tokens`).
                    let own = own.get_or_insert_with(|| {
                        oauth::own_tokens(&self.auth.oauth, &self.merged_vars_map())
                    });
                    let (stored, shown) = match f {
                        OAuthField::AccessToken => {
                            (&self.auth.oauth.access_token, &own.access_token)
                        }
                        _ => (&self.auth.oauth.refresh_token, &own.refresh_token),
                    };
                    let has = !shown.is_empty();
                    let val = if !has && !stored.is_empty() {
                        "(no token for this profile yet)".to_string()
                    } else {
                        mask_token(shown)
                    };
                    let expires_at = own.expires_at;
                    spans.push(Span::styled(
                        val,
                        Style::default()
                            .fg(if has { Color::LightYellow } else { Color::DarkGray })
                            .italic(),
                    ));
                    if matches!(f, OAuthField::AccessToken) && expires_at > 0 {
                        let now = now_secs();
                        let secs = expires_at - now;
                        let exp = if secs <= 0 {
                            "  (expired)".to_string()
                        } else if secs < 60 {
                            format!("  exp in {}s", secs)
                        } else if secs < 3600 {
                            format!("  exp in {}m", secs / 60)
                        } else {
                            format!("  exp in {}h", secs / 3600)
                        };
                        spans.push(Span::styled(
                            exp,
                            Style::default().fg(Color::DarkGray).italic(),
                        ));
                    }
                }
                _ => {
                    let editing_now = editing == Some(EditTarget::OAuth(f));
                    let buf = self.oauth_field_buf(f).cloned().unwrap_or_default();
                    let secret = matches!(
                        f,
                        OAuthField::ClientSecret | OAuthField::Password | OAuthField::AuthCode
                    );
                    let display = if buf.is_empty() && !editing_now {
                        "(empty)".to_string()
                    } else if secret && !editing_now {
                        mask_token(&buf)
                    } else {
                        buf
                    };
                    let style = if editing_now {
                        Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
                    } else if display == "(empty)" {
                        Style::default().fg(Color::DarkGray).italic()
                    } else {
                        Style::default().fg(Color::LightYellow)
                    };
                    if editing_now {
                        spans.extend(edit_spans(&display, self.edit_cursor, style));
                    } else {
                        spans.push(Span::styled(display, style));
                    }
                }
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "f fetch token (a preset's: cached while good) | g generate auth URL (AuthCode) | o clear tokens (o then f: a new one)",
            Style::default().fg(Color::DarkGray).italic(),
        )));
        lines
    }

    fn render_scripts(&self, frame: &mut Frame, area: Rect) {
        let halves = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Fill(1),
            Constraint::Fill(1),
        ])
        .split(area);

        let pane_focused = self.focused == Pane::Request;
        let pre_focused = pane_focused && self.script_field == ScriptField::Pre;
        let post_focused = pane_focused && self.script_field == ScriptField::Post;
        let tests_focused = pane_focused && self.script_field == ScriptField::Tests;
        let editing_pre = self.edit_target == Some(EditTarget::PreScript);
        let editing_post = self.edit_target == Some(EditTarget::PostScript);

        render_script_block(
            frame,
            halves[0],
            "pre-request",
            self.pre_lang,
            &self.pre_script,
            pre_focused,
            editing_pre,
        );
        render_script_block(
            frame,
            halves[1],
            "post-response",
            self.post_lang,
            &self.post_script,
            post_focused,
            editing_post,
        );
        render_script_block(
            frame,
            halves[2],
            "tests (test / expect)",
            self.post_lang,
            &self.tests,
            tests_focused,
            false,
        );
    }

    /// The Vars sub-tab: `vars:pre-request` (set before the request, over
    /// the profile) and `vars:post-response` (set into the profile after
    /// it; `res.body.token` paths).
    fn render_vars(&self, frame: &mut Frame, area: Rect) {
        let dim = Style::default().fg(Color::DarkGray);
        let key = Style::default().fg(Color::LightCyan);
        let mut lines: Vec<Line<'static>> = vec![Line::styled(
            "request vars as .bru blocks (e / Enter edits)",
            dim.italic(),
        )];
        for (title, help, rows) in [
            (
                "vars:pre-request",
                "set before the request, over the profile",
                &self.vars_pre,
            ),
            (
                "vars:post-response",
                "set into the profile after the response: res.body.<path>, res.headers.<name>, res.status",
                &self.vars_post,
            ),
        ] {
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled(title.to_string(), Style::default().fg(Color::LightMagenta).bold()),
                Span::styled(format!("  {help}"), dim),
            ]));
            if rows.is_empty() {
                lines.push(Line::styled("  (none)", dim));
            }
            for p in rows.iter() {
                let style = if p.enabled { key } else { dim };
                lines.push(Line::from(vec![
                    Span::styled(format!("  {}{}", if p.enabled { "" } else { "~" }, p.key), style),
                    Span::styled(": ".to_string(), dim),
                    Span::raw(p.value.clone()),
                ]));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }

    /// The Docs sub-tab: the request's notes as text.
    fn render_docs(&self, frame: &mut Frame, area: Rect) {
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines: Vec<Line<'static>> =
            vec![Line::styled("docs (e / Enter edits; Bruno's docs block)", dim.italic())];
        lines.push(Line::raw(""));
        if self.notes.trim().is_empty() {
            lines.push(Line::styled("(no docs)", dim));
        } else {
            lines.extend(self.notes.lines().map(|l| Line::raw(l.to_string())));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }

    fn render_response_status(&self, frame: &mut Frame, area: Rect) {
        let line = match &self.response {
            ResponseState::None => Line::from(Span::styled(
                " - no response yet - ",
                Style::default().fg(Color::DarkGray),
            )),
            ResponseState::Pending { method, url } => Line::from(vec![
                Span::styled(
                    " ... sending ",
                    Style::default().fg(Color::Black).bg(Color::LightYellow).bold(),
                ),
                Span::raw(" "),
                Span::styled(method.clone(), Style::default().fg(method_color(method)).bold()),
                Span::raw(" "),
                Span::styled(url.clone(), Style::default().fg(Color::LightCyan)),
            ]),
            ResponseState::Streaming(st) => Self::stream_status_line(st),
            ResponseState::Done(d) => {
                let status_bg = if d.status < 300 {
                    Color::LightGreen
                } else if d.status < 400 {
                    Color::LightCyan
                } else if d.status < 500 {
                    Color::LightYellow
                } else {
                    Color::LightRed
                };
                let mut line = Line::from(vec![
                    Span::styled(
                        format!(" {} {} ", d.status, d.status_text),
                        Style::default().fg(Color::Black).bg(status_bg).bold(),
                    ),
                    Span::styled(" | ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{} ms", d.elapsed_ms),
                        Style::default().fg(Color::LightYellow),
                    ),
                    Span::styled(" | ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format_size(d.size_bytes),
                        Style::default().fg(Color::LightCyan),
                    ),
                ]);
                let (passed, total) = asserts::tally(&d.checks);
                if total > 0 {
                    line.push_span(Span::styled(" | ", Style::default().fg(Color::DarkGray)));
                    line.push_span(Span::styled(
                        format!("checks {passed}/{total}"),
                        Style::default()
                            .fg(if passed < total {
                                Color::LightRed
                            } else {
                                Color::LightGreen
                            })
                            .bold(),
                    ));
                }
                if d.stopped {
                    line.push_span(Span::styled(
                        " | stopped",
                        Style::default().fg(Color::LightYellow),
                    ));
                }
                line
            }
            ResponseState::Error(e) => Line::from(vec![
                Span::styled(
                    " ERROR ",
                    Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                ),
                Span::raw(" "),
                Span::styled(e.clone(), Style::default().fg(Color::LightRed)),
            ]),
        };
        frame.render_widget(Paragraph::new(line), area);
    }

    fn render_cookie_lines(&self) -> Vec<Line<'static>> {
        let env = self.active_env.and_then(|i| self.envs.get(i));
        let Some(env) = env else {
            return vec![Line::from(Span::styled(
                "(no active profile - E picks one, v creates one)",
                Style::default().fg(Color::DarkGray).italic(),
            ))];
        };
        if env.cookies.is_empty() {
            return vec![Line::from(Span::styled(
                "(no cookies in this profile's jar)",
                Style::default().fg(Color::DarkGray).italic(),
            ))];
        }
        let now = now_secs();
        let mut grouped: BTreeMap<String, Vec<&StoredCookie>> = BTreeMap::new();
        for c in &env.cookies {
            grouped
                .entry(c.domain.clone())
                .or_default()
                .push(c);
        }
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                format!(" jar | profile: {} | {} cookie(s) ", env.name, env.cookies.len()),
                Style::default().fg(Color::Black).bg(Color::LightMagenta).bold(),
            ),
        ]));
        lines.push(Line::raw(""));
        for (domain, cookies) in grouped {
            lines.push(Line::from(Span::styled(
                domain,
                Style::default().fg(Color::LightCyan).bold(),
            )));
            for c in cookies {
                let expired = c.is_expired(now);
                let exp = match c.expires_at {
                    Some(_) if expired => " (expired)".to_string(),
                    Some(ts) => {
                        let secs = (ts - now).max(0);
                        if secs < 60 {
                            format!(" exp in {}s", secs)
                        } else if secs < 3600 {
                            format!(" exp in {}m", secs / 60)
                        } else if secs < 86400 {
                            format!(" exp in {}h", secs / 3600)
                        } else {
                            format!(" exp in {}d", secs / 86400)
                        }
                    }
                    None => " (session)".to_string(),
                };
                let mut flags = String::new();
                if c.secure {
                    flags.push_str(" secure");
                }
                if c.http_only {
                    flags.push_str(" httponly");
                }
                let val_style = if expired {
                    Style::default().fg(Color::DarkGray).add_modifier(Modifier::CROSSED_OUT)
                } else {
                    Style::default().fg(Color::LightYellow)
                };
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(
                        format!("{} = ", c.name),
                        Style::default().fg(Color::LightBlue).bold(),
                    ),
                    Span::styled(c.value.clone(), val_style),
                    Span::styled(exp, Style::default().fg(Color::DarkGray)),
                    Span::styled(flags, Style::default().fg(Color::DarkGray).italic()),
                ]));
            }
            lines.push(Line::raw(""));
        }
        lines
    }

    fn render_response_pane(&mut self, frame: &mut Frame, area: Rect) {
        // WebSocket sessions take over the whole response pane —
        // tabs / cookies / logs make no sense for a streaming
        // connection.
        if self.ws_session.is_some() {
            self.render_ws_pane(frame, area);
            return;
        }
        let (border_color, _) = pane_colors(self.focused == Pane::Response);
        let v = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        let titles: Vec<Line> = RESPONSE_TABS.iter().map(|t| Line::from(*t)).collect();
        let tabs = Tabs::new(titles)
            .select(self.response_tab)
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(Style::default().fg(Color::LightMagenta).bold());
        frame.render_widget(tabs, v[0]);

        // `D`: the diff against an example, in the body's place.
        if RESPONSE_TABS[self.response_tab] == "Body" && self.resp_view.diff.is_some() {
            self.render_diff(frame, v[1]);
            return;
        }
        // The Body of a finished (or streaming) response: the windowed view.
        if RESPONSE_TABS[self.response_tab] == "Body"
            && let Some(doc) = self.resp_doc()
        {
            self.render_resp_body(frame, v[1], &doc);
            return;
        }

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        let lines = match (
            &self.response,
            RESPONSE_TABS[self.response_tab],
            &self.script_logs,
        ) {
            (_, "Logs", logs) => render_logs_lines(logs),
            (ResponseState::None, _, _) => vec![Line::from(Span::styled(
                "(no response - press 's' to send)",
                Style::default().fg(Color::DarkGray).italic(),
            ))],
            (ResponseState::Pending { .. }, _, _) => vec![Line::from(Span::styled(
                "(waiting for response...)",
                Style::default().fg(Color::DarkGray).italic(),
            ))],
            (ResponseState::Error(e), _, _) => vec![Line::from(Span::styled(
                e.clone(),
                Style::default().fg(Color::LightRed),
            ))],
            (ResponseState::Streaming(st), "Headers", _) => st
                .headers
                .iter()
                .map(|(k, v)| {
                    Line::from(vec![
                        Span::styled(
                            format!("{}: ", k),
                            Style::default().fg(Color::LightBlue).bold(),
                        ),
                        Span::styled(v.clone(), Style::default().fg(Color::LightYellow)),
                    ])
                })
                .collect(),
            (ResponseState::Done(d), "Headers", _) => d
                .headers
                .iter()
                .map(|(k, v)| {
                    Line::from(vec![
                        Span::styled(
                            format!("{}: ", k),
                            Style::default().fg(Color::LightBlue).bold(),
                        ),
                        Span::styled(v.clone(), Style::default().fg(Color::LightYellow)),
                    ])
                })
                .collect(),
            (ResponseState::Done(_), "Cookies", _) => self.render_cookie_lines(),
            _ => Vec::new(),
        };

        let p = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });
        frame.render_widget(p, v[1]);
    }

    /// Streaming-WS variant of `render_response_pane`. Header line
    /// shows the URL + status; body lists every message; footer is
    /// the input bar. Doesn't take over the focus / pane wiring —
    /// the keyboard handler still routes here through
    /// `handle_response_key` (so `[` / `]` / `H` / `L` continue to
    /// work for pane / tab nav).
    fn render_ws_pane(&self, frame: &mut Frame, area: Rect) {
        let (border_color, _) = pane_colors(self.focused == Pane::Response);
        let Some(session) = self.ws_session.as_ref() else { return };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner);

        // Header.
        let (status_label, status_color) = match &session.status {
            WsStatus::Connecting => ("connecting".to_string(), Color::LightYellow),
            WsStatus::Open => ("open".into(), Color::LightGreen),
            WsStatus::Closed(d) => (format!("closed ({d})"), Color::DarkGray),
            WsStatus::Error(e) => (format!("error: {e}"), Color::LightRed),
        };
        let header = Line::from(vec![
            Span::styled(
                " WS ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .bold(),
            ),
            Span::raw(" "),
            Span::styled(session.url.clone(), Style::default().fg(Color::LightBlue)),
            Span::raw("  "),
            Span::styled(status_label, Style::default().fg(status_color).bold()),
        ]);
        frame.render_widget(Paragraph::new(header), chunks[0]);

        // Transcript. Show the trailing N messages where N fits the
        // pane height. Simple drop-from-the-top model — the input
        // bar always sits at the bottom.
        let body_h = chunks[1].height as usize;
        let start = session.messages.len().saturating_sub(body_h);
        let lines: Vec<Line<'static>> = session.messages[start..]
            .iter()
            .map(|m| match m {
                WsMessage::System(text) => Line::from(Span::styled(
                    format!("- {text}"),
                    Style::default().fg(Color::DarkGray).italic(),
                )),
                WsMessage::Sent(text) => Line::from(vec![
                    Span::styled("> ", Style::default().fg(Color::LightGreen).bold()),
                    Span::styled(text.clone(), Style::default().fg(Color::Gray)),
                ]),
                WsMessage::Received(text) => Line::from(vec![
                    Span::styled("< ", Style::default().fg(Color::LightCyan).bold()),
                    Span::styled(text.clone(), Style::default().fg(Color::White)),
                ]),
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }),
            chunks[1],
        );

        // Input bar.
        let footer_spans = if session.editing {
            vec![
                Span::styled(
                    " > ",
                    Style::default().fg(Color::LightCyan).bold(),
                ),
                Span::styled(
                    session.input.clone(),
                    Style::default().fg(Color::White).bold(),
                ),
                kludge_tab_api::cursor_mark(),
            ]
        } else {
            let live = matches!(session.status, WsStatus::Open);
            let hint = if live {
                "press `i` to type a message | Enter to send | `x` to close socket"
            } else {
                "session not open | `x` to dismiss | `s` (on URL) to reconnect"
            };
            vec![Span::styled(hint, Style::default().fg(Color::DarkGray))]
        };
        let footer = Line::from(footer_spans);
        kludge_tab_api::place_cursor_at_mark(
            frame,
            chunks[2],
            std::slice::from_ref(&footer),
            false,
        );
        frame.render_widget(Paragraph::new(footer), chunks[2]);
    }
}

fn render_logs_lines(logs: &ScriptLogs) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    if !logs.pre.ran && !logs.post.ran {
        return vec![Line::from(Span::styled(
            "(no scripts ran on the last send)",
            Style::default().fg(Color::DarkGray).italic(),
        ))];
    }
    push_log_section(&mut lines, "pre-request", &logs.pre);
    if logs.pre.ran && logs.post.ran {
        lines.push(Line::raw(""));
    }
    push_log_section(&mut lines, "post-response", &logs.post);
    lines
}

fn push_log_section(lines: &mut Vec<Line<'static>>, title: &str, out: &ScriptOutput) {
    if !out.ran {
        return;
    }
    let lang = out.lang.map(|l| l.label()).unwrap_or("?");
    lines.push(Line::from(vec![
        Span::styled(
            format!("── {title} ", ),
            Style::default().fg(Color::LightMagenta).bold(),
        ),
        Span::styled(
            format!("[{lang}] "),
            Style::default().fg(Color::LightYellow),
        ),
        Span::styled(
            format!("(exit {})", out.status),
            Style::default().fg(if out.status == 0 {
                Color::LightGreen
            } else {
                Color::LightRed
            }),
        ),
    ]));
    if !out.stdout.is_empty() {
        lines.push(Line::from(Span::styled(
            "stdout:",
            Style::default().fg(Color::LightCyan),
        )));
        for l in out.stdout.lines() {
            lines.push(Line::from(Span::raw(l.to_string())));
        }
    }
    if !out.stderr.is_empty() {
        lines.push(Line::from(Span::styled(
            "stderr:",
            Style::default().fg(Color::LightRed),
        )));
        for l in out.stderr.lines() {
            lines.push(Line::from(Span::styled(
                l.to_string(),
                Style::default().fg(Color::LightRed),
            )));
        }
    }
}

fn render_script_block(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lang: ScriptLang,
    text: &str,
    focused: bool,
    editing: bool,
) {
    let border_color = if focused {
        if editing {
            Color::LightGreen
        } else {
            Color::LightMagenta
        }
    } else {
        Color::DarkGray
    };
    let title_color = if focused { Color::LightMagenta } else { Color::DarkGray };
    let lang_color = match lang {
        ScriptLang::Js => Color::LightYellow,
        ScriptLang::Python => Color::LightBlue,
    };
    let title_line = vec![
        Span::styled(format!(" {title} "), Style::default().fg(title_color)),
        Span::styled(
            format!("[{}] ", lang.label()),
            Style::default().fg(lang_color).bold(),
        ),
        Span::styled("(t)", Style::default().fg(Color::DarkGray).italic()),
        Span::raw(" "),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Line::from(title_line))
        .border_style(Style::default().fg(border_color));

    let mut lines: Vec<Line<'static>> = if text.is_empty() && !editing {
        vec![Line::from(Span::styled(
            "(empty - Enter to edit)",
            Style::default().fg(Color::DarkGray).italic(),
        ))]
    } else {
        text.split('\n')
            .map(|l| Line::from(Span::raw(l.to_string())))
            .collect()
    };
    if editing {
        if let Some(last) = lines.last_mut() {
            last.spans
                .push(Span::styled("▏", Style::default().fg(Color::LightMagenta)));
        } else {
            lines.push(Line::from(Span::styled(
                "▏",
                Style::default().fg(Color::LightMagenta),
            )));
        }
    }
    let p = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });
    frame.render_widget(p, area);
}

fn body_kind_selector_line(active: BodyKind, kinds: &[BodyKind]) -> Line<'static> {
    let mut spans = vec![Span::styled(
        "type:  ",
        Style::default().fg(Color::DarkGray),
    )];
    for (i, k) in kinds.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ", Style::default()));
        }
        let style = if *k == active {
            Style::default().fg(Color::Black).bg(Color::LightYellow).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        spans.push(Span::styled(format!(" {} ", k.label()), style));
    }
    spans.push(Span::styled(
        "    (`t` next | `T` prev)",
        Style::default().fg(Color::DarkGray).italic(),
    ));
    Line::from(spans)
}

fn auth_kind_selector_line(active: AuthKind, kinds: &[AuthKind], width: usize) -> Line<'static> {
    // Nine kinds don't fit a narrow pane: start late enough that the
    // active one shows (`< ` says some are hidden on the left).
    let at = kinds.iter().position(|k| *k == active).unwrap_or(0);
    let span_len = |from: usize, to: usize| -> usize {
        7 + kinds[from..=to].iter().map(|k| k.label().len() + 3).sum::<usize>()
    };
    let mut from = 0;
    while from < at && span_len(from, at) + if from > 0 { 2 } else { 0 } > width {
        from += 1;
    }
    let mut spans = vec![Span::styled(
        "type:  ",
        Style::default().fg(Color::DarkGray),
    )];
    if from > 0 {
        spans.push(Span::styled("< ", Style::default().fg(Color::DarkGray)));
    }
    for (i, k) in kinds.iter().enumerate().skip(from) {
        if i > from {
            spans.push(Span::styled(" ", Style::default()));
        }
        let style = if *k == active {
            Style::default().fg(Color::Black).bg(Color::LightYellow).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        spans.push(Span::styled(format!(" {} ", k.label()), style));
    }
    if span_len(from, kinds.len() - 1) + 22 <= width {
        spans.push(Span::styled(
            "   (t next | T prev)",
            Style::default().fg(Color::DarkGray).italic(),
        ));
    }
    Line::from(spans)
}

/// `cursor`: the edit cursor (a byte index into `value`), used while
/// `editing`.
fn auth_field_line(
    label: &str,
    value: &str,
    selected: bool,
    editing: bool,
    mask: bool,
    cursor: usize,
) -> Line<'static> {
    let cursor_prefix = if selected { "> " } else { "  " };
    let label_str = format!("{:<10}", label);
    let display = if mask && !value.is_empty() {
        "*".repeat(value.chars().count())
    } else if value.is_empty() && !editing {
        "(empty)".to_string()
    } else {
        value.to_string()
    };
    let value_style = if editing {
        Style::default().fg(Color::Black).bg(Color::LightGreen).bold()
    } else if value.is_empty() {
        Style::default().fg(Color::DarkGray).italic()
    } else {
        Style::default().fg(Color::LightYellow)
    };
    let prefix_color = if selected { Color::LightMagenta } else { Color::DarkGray };
    let mut spans = vec![
        Span::styled(cursor_prefix, Style::default().fg(prefix_color).bold()),
        Span::styled(label_str, Style::default().fg(Color::DarkGray)),
    ];
    if editing {
        // `display` is the value or as many `*`s: the same char count.
        let at = value
            .char_indices()
            .take_while(|(b, _)| *b < cursor.min(value.len()))
            .count();
        let byte = display
            .char_indices()
            .nth(at)
            .map_or(display.len(), |(b, _)| b);
        spans.extend(edit_spans(&display, byte, value_style));
    } else {
        spans.push(Span::styled(display, value_style));
    }
    Line::from(spans)
}

/// `text` as spans split at byte `cursor` (clamped to a char boundary)
/// with a [`kludge_tab_api::cursor_mark`] between: the field being
/// edited, where the terminal cursor goes.
fn edit_spans(text: &str, cursor: usize, style: Style) -> Vec<Span<'static>> {
    let mut at = cursor.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    vec![
        Span::styled(text[..at].to_string(), style),
        kludge_tab_api::cursor_mark(),
        Span::styled(text[at..].to_string(), style),
    ]
}

fn pane_colors(focused: bool) -> (Color, Color) {
    if focused {
        (Color::LightMagenta, Color::LightMagenta)
    } else {
        (Color::DarkGray, Color::LightCyan)
    }
}

fn method_color(method: &str) -> Color {
    match method.to_ascii_uppercase().as_str() {
        "GET" => Color::LightGreen,
        "POST" => Color::LightYellow,
        "PUT" => Color::LightCyan,
        "PATCH" => Color::LightBlue,
        "DELETE" => Color::LightRed,
        "HEAD" => Color::Magenta,
        "OPTIONS" => Color::Gray,
        _ => Color::White,
    }
}

fn prompt_line(
    badge: &'static str,
    bg: Color,
    target: Option<String>,
    input: &str,
    suffix: &'static str,
) -> Line<'static> {
    let mut spans = vec![
        Span::styled(badge, Style::default().fg(Color::Black).bg(bg).bold()),
        Span::raw(" "),
    ];
    if let Some(t) = target {
        spans.push(Span::styled(t, Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(" -> ", Style::default().fg(Color::DarkGray)));
    }
    spans.push(Span::raw(input.to_string()));
    spans.push(kludge_tab_api::cursor_mark());
    spans.push(Span::styled(
        suffix,
        Style::default().fg(Color::DarkGray),
    ));
    Line::from(spans)
}

fn format_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Display-friendly mask for a token: keeps the first/last few chars,
/// hides the middle. Empty input returns "(none)".
fn mask_token(t: &str) -> String {
    if t.is_empty() {
        return "(none)".to_string();
    }
    let cs: Vec<char> = t.chars().collect();
    if cs.len() <= 12 {
        return "*".repeat(cs.len());
    }
    let head: String = cs.iter().take(4).collect();
    let tail: String = cs.iter().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{}...{}", head, tail)
}

/// Truncate `s` to at most `max` chars, appending `...` if truncated.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max <= 3 {
        return s.chars().take(max).collect();
    }
    let mut out: String = s.chars().take(max - 3).collect();
    out.push_str("...");
    out
}

/// Guess MIME from path extension. Falls back to `application/octet-stream`.
fn guess_mime_from_path(path: &str) -> &'static str {
    let p = path.to_ascii_lowercase();
    let ext = p.rsplit('.').next().unwrap_or("");
    match ext {
        "json" => "application/json",
        "xml" => "application/xml",
        "txt" | "log" | "md" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "application/javascript",
        "csv" => "text/csv",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "tar" => "application/x-tar",
        "wasm" => "application/wasm",
        "yaml" | "yml" => "application/yaml",
        _ => "application/octet-stream",
    }
}

/// "5s ago", "2m ago", … from epoch micros.
fn friendly_age(now_secs_now: i64, ts_micros: i64) -> String {
    let secs = now_secs_now - ts_micros / 1_000_000;
    if secs < 0 {
        return "just now".into();
    }
    if secs < 5 {
        return "just now".into();
    }
    if secs < 60 {
        return format!("{}s ago", secs);
    }
    if secs < 3600 {
        return format!("{}m ago", secs / 60);
    }
    if secs < 86400 {
        return format!("{}h ago", secs / 3600);
    }
    format!("{}d ago", secs / 86400)
}

/// Largest byte index `< byte_idx` that lands on a UTF-8 char boundary.
fn prev_char_boundary(s: &str, byte_idx: usize) -> usize {
    if byte_idx == 0 {
        return 0;
    }
    let mut i = byte_idx - 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Smallest byte index `> byte_idx` that lands on a UTF-8 char boundary.
/// Generate a base64url-no-pad random string from `byte_count` random bytes.
/// Reads `/dev/urandom`; falls back to a time-derived sequence if unavailable.
fn random_b64url(byte_count: usize) -> String {
    use base64::Engine;
    use std::io::Read;
    let mut buf = vec![0u8; byte_count];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_err() {
            time_seed_bytes(&mut buf);
        }
    } else {
        time_seed_bytes(&mut buf);
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&buf)
}

fn time_seed_bytes(buf: &mut [u8]) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, b) in buf.iter_mut().enumerate() {
        *b = ((nanos >> ((i * 7) % 121)) ^ (i as u128 * 0x9E3779B97F4A7C15)) as u8;
    }
}

/// PKCE S256 challenge: base64url-no-pad(SHA-256(verifier)).
fn pkce_challenge(verifier: &str) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(h.finalize())
}

/// Extract `code=...` from a pasted redirect URL, or return None if the input
/// already looks like a bare code (no `?` / `=`).
fn extract_oauth_code(raw: &str) -> Option<String> {
    let s = raw.trim();
    if !s.contains('?') && !s.contains('=') {
        return None;
    }
    let q = s.split_once('?').map(|(_, q)| q).unwrap_or(s);
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "code" {
                return Some(urlencoding_decode(v));
            }
        }
    }
    None
}

async fn perform_oauth_token_fetch(
    token_url: String,
    form: Vec<(String, String)>,
    client_id: String,
    client_secret: String,
) -> OAuthMsg {
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(e) => return OAuthMsg::Error(format!("client: {e}")),
    };
    let mut req = client.post(&token_url).form(&form);
    // Some servers require Basic-auth client credentials in addition to
    // the form fields (RFC 6749 §2.3.1). Only set when both are non-empty.
    if !client_id.is_empty() && !client_secret.is_empty() {
        req = req.basic_auth(&client_id, Some(&client_secret));
    }
    req = req.header("accept", "application/json");

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return OAuthMsg::Error(format!("request: {e}")),
    };
    let status = resp.status();
    let text = match resp.text().await {
        Ok(t) => t,
        Err(e) => return OAuthMsg::Error(format!("read body: {e}")),
    };
    if !status.is_success() {
        return OAuthMsg::Error(format!("{} {}", status.as_u16(), text));
    }
    let json: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return OAuthMsg::Error(format!("non-json response: {} (body: {})", e, text)),
    };
    let access = json
        .get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if access.is_empty() {
        return OAuthMsg::Error(format!("no access_token in response: {}", text));
    }
    let refresh = json
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let expires_in = json
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    OAuthMsg::Done {
        access_token: access,
        refresh_token: refresh,
        expires_in,
    }
}

fn next_char_boundary(s: &str, byte_idx: usize) -> usize {
    let len = s.len();
    if byte_idx >= len {
        return len;
    }
    let mut i = byte_idx + 1;
    while i < len && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn now_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

fn host_of(url: &str) -> Option<String> {
    let after_scheme = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host_part = after_scheme.split('/').next().unwrap_or("");
    let host = host_part.split('@').last().unwrap_or(host_part);
    let host = host.split(':').next().unwrap_or(host);
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn matches_host(cookie_domain: &str, request_host: &str) -> bool {
    let dom = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    if dom.is_empty() {
        return true;
    }
    request_host == dom || request_host.ends_with(&format!(".{dom}"))
}

impl StoredCookie {
    fn is_expired(&self, now_secs: i64) -> bool {
        match self.expires_at {
            Some(exp) => exp <= now_secs,
            None => false,
        }
    }
}

fn parse_set_cookie(raw: &str, request_host: &str) -> Option<StoredCookie> {
    let mut parts = raw.split(';').map(str::trim).filter(|s| !s.is_empty());
    let first = parts.next()?;
    let (name, value) = first.split_once('=')?;
    let mut cookie = StoredCookie {
        name: name.trim().to_string(),
        value: value.trim().to_string(),
        domain: request_host.to_string(),
        path: "/".into(),
        secure: false,
        http_only: false,
        expires_at: None,
    };
    let mut max_age: Option<i64> = None;
    let mut explicit_expires: Option<i64> = None;
    for attr in parts {
        if attr.eq_ignore_ascii_case("secure") {
            cookie.secure = true;
            continue;
        }
        if attr.eq_ignore_ascii_case("httponly") {
            cookie.http_only = true;
            continue;
        }
        if let Some((k, v)) = attr.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            match k.to_ascii_lowercase().as_str() {
                "domain" => cookie.domain = v.trim_start_matches('.').to_ascii_lowercase(),
                "path" => cookie.path = v.to_string(),
                "expires" => {
                    if let Ok(parsed) = parse_http_date(v) {
                        explicit_expires = Some(parsed);
                    }
                }
                "max-age" => {
                    if let Ok(secs) = v.parse::<i64>() {
                        max_age = Some(now_secs().saturating_add(secs));
                    }
                }
                _ => {}
            }
        }
    }
    cookie.expires_at = max_age.or(explicit_expires);
    if cookie.name.is_empty() {
        return None;
    }
    Some(cookie)
}

/// Tiny IMF-fixdate parser. Accepts the canonical "Sun, 06 Nov 1994
/// 08:49:37 GMT" form. Returns unix-secs on success. Good enough for
/// cookies; not a general HTTP-date parser.
fn parse_http_date(s: &str) -> Result<i64, ()> {
    // We don't pull chrono just for this — rough best-effort: extract
    // Y/M/D/H/M/S, compute days-since-epoch ourselves.
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 6 {
        return Err(());
    }
    // Format: [Day,] DD Mon YYYY HH:MM:SS GMT
    let (day_idx, mon_idx, year_idx, time_idx) = if parts[0].ends_with(',') {
        (1, 2, 3, 4)
    } else {
        (0, 1, 2, 3)
    };
    let day: i64 = parts.get(day_idx).ok_or(())?.parse().map_err(|_| ())?;
    let month = match parts.get(mon_idx).ok_or(())?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return Err(()),
    };
    let year: i64 = parts.get(year_idx).ok_or(())?.parse().map_err(|_| ())?;
    let time = parts.get(time_idx).ok_or(())?;
    let mut tparts = time.split(':');
    let h: i64 = tparts.next().ok_or(())?.parse().map_err(|_| ())?;
    let m: i64 = tparts.next().ok_or(())?.parse().map_err(|_| ())?;
    let s: i64 = tparts.next().ok_or(())?.parse().map_err(|_| ())?;
    Ok(days_from_civil(year, month as u32, day as u32) * 86400 + h * 3600 + m * 60 + s)
}

/// Howard Hinnant's days-from-civil. Good for any year.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let doy =
        (153u64 * (if m > 2 { m - 3 } else { m + 9 }) as u64 + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

struct ParsedCurl {
    method: String,
    url: String,
    params: Vec<KvPair>,
    headers: Vec<KvPair>,
    body: Option<String>,
    body_content_type: Option<String>,
    body_form: Option<Vec<KvPair>>,
    body_kind: Option<BodyKind>,
    basic_user: Option<String>,
    basic_pass: Option<String>,
    timeout_ms: Option<u64>,
    follow_redirects: bool,
    /// `-F name=value` / `-F name=@path` parts.
    multipart: Vec<MultipartRow>,
}

/// Components of a URL the way the yank chord wants them. Host
/// includes port if present. Path includes the leading `/` (empty if
/// the URL stops at the host). Query is the bit after `?`, no leading
/// `?` and no fragment.
struct UrlParts {
    host: String,
    path: String,
    query: String,
}

/// Split a URL into host / path / query without pulling in the `url`
/// crate. We accept whatever the user typed — scheme optional,
/// trailing whitespace tolerated, `?` and `#` handled in either
/// order — and skip env-var resolution (yanking the raw form is
/// more useful for copy-paste into other tools).
fn split_url_parts(url: &str) -> UrlParts {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .find("://")
        .map(|i| &trimmed[i + 3..])
        .unwrap_or(trimmed);
    // Trim fragment first — `#` is client-side only and almost never
    // worth copying.
    let no_frag = after_scheme.split_once('#').map(|(a, _)| a).unwrap_or(after_scheme);
    let (host_path, query) = no_frag
        .split_once('?')
        .map(|(a, b)| (a, b.to_string()))
        .unwrap_or((no_frag, String::new()));
    let (host, path) = match host_path.find('/') {
        Some(i) => (host_path[..i].to_string(), host_path[i..].to_string()),
        None => (host_path.to_string(), String::new()),
    };
    UrlParts { host, path, query }
}

/// Squish long text down to fit on the status line. Adds a tail
/// ellipsis when it does. Used by `copy_url_part` so a 2KB URL
/// doesn't blow out the bottom of the screen.
fn shorten_for_status(s: &str) -> String {
    const MAX: usize = 80;
    if s.chars().count() <= MAX {
        return s.to_string();
    }
    let truncated: String = s.chars().take(MAX - 3).collect();
    format!("{truncated}...")
}

/// curl flags that take no value: accepted and ignored (a flag kludge
/// does not know is taken to have a value, so one missing here would eat
/// the URL after it).
const CURL_NO_ARG: &[&str] = &[
    "-k", "--insecure", "--compressed", "-s", "--silent", "-S", "--show-error", "-i",
    "--include", "-v", "--verbose", "-f", "--fail", "--fail-with-body", "-g", "--globoff",
    "-N", "--no-buffer", "-#", "--progress-bar", "--no-progress-meter", "-q", "--disable",
    "-0", "--http1.0", "--http1.1", "--http2", "--http2-prior-knowledge", "--http3",
    "--http3-only", "-4", "--ipv4", "-6", "--ipv6", "--digest", "--ntlm", "--ntlm-wb",
    "--basic", "--anyauth", "--negotiate", "--path-as-is", "--raw", "--tr-encoding",
    "--no-keepalive", "--tcp-nodelay", "--no-sessionid", "--no-alpn", "--no-npn", "--ssl",
    "--ssl-reqd", "-1", "--tlsv1", "--tlsv1.0", "--tlsv1.1", "--tlsv1.2", "--tlsv1.3",
    "-2", "-3", "--sslv2", "--sslv3", "-O", "--remote-name", "-J", "--remote-header-name",
    "-R", "--remote-time", "-Z", "--parallel", "-j", "--junk-session-cookies", "-n",
    "--netrc", "--netrc-optional", "-l", "--list-only", "-a", "--append", "-B",
    "--use-ascii", "-p", "--proxytunnel", "--proxy-insecure", "--location-trusted",
    "--post301", "--post302", "--post303", "--styled-output", "--no-styled-output",
];

/// The short flags that take a value: `-XPOST` / `-HAccept: x` carry it
/// attached.
const CURL_SHORT_ARG: &str = "XHdFuAebUmoxTcrEKDyYzCwtQ";

/// `shell_words` tokens as `parse_curl` reads them: `--name=value` split
/// in two (Bruno / httpsnippet write `--url=...` too), a short flag with
/// its value attached split (`-XPOST`), combined short flags spread
/// (`-sSL` = `-s -S -L`). A token none of that fits is left as it is.
fn curl_tokens(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    let mut value_next = false;
    for tok in raw {
        // A flag's value (`-d '-x'`) is never read as flags.
        if std::mem::take(&mut value_next) {
            out.push(tok);
            continue;
        }
        value_next = curl_token(&mut out, tok);
    }
    out
}

/// Whether a flag reads the next token as its value: every flag but the
/// ones known to take none.
fn curl_takes_value(flag: &str) -> bool {
    !CURL_NO_ARG.contains(&flag)
        && !matches!(flag, "-L" | "--location" | "-G" | "--get" | "-I" | "--head")
}

/// One raw token into `out` (see [`curl_tokens`]); true when it ends in
/// a flag whose value is the next token.
fn curl_token(out: &mut Vec<String>, tok: String) -> bool {
    if let Some(rest) = tok.strip_prefix("--") {
        if let Some((name, value)) = rest.split_once('=')
            && !name.is_empty()
        {
            out.push(format!("--{name}"));
            out.push(value.to_string());
            return false;
        }
        let takes = !rest.is_empty() && curl_takes_value(&tok);
        out.push(tok);
        return takes;
    }
    let Some(rest) = tok.strip_prefix('-') else {
        out.push(tok);
        return false;
    };
    if rest.chars().count() < 2 {
        let takes = !rest.is_empty() && curl_takes_value(&tok);
        out.push(tok);
        return takes;
    }
    let mut spread = Vec::new();
    for (at, c) in rest.char_indices() {
        if CURL_SHORT_ARG.contains(c) {
            spread.push(format!("-{c}"));
            let value = &rest[at + c.len_utf8()..];
            let attached = !value.is_empty();
            if attached {
                spread.push(value.to_string());
            }
            out.extend(spread);
            return !attached;
        }
        let flag = format!("-{c}");
        if !curl_takes_value(&flag) {
            spread.push(flag);
        } else {
            // Not a flag kludge knows: leave the token whole.
            out.push(tok);
            return false;
        }
    }
    out.extend(spread);
    false
}

fn parse_curl(input: &str) -> Option<ParsedCurl> {
    let collapsed = input.replace("\\\n", " ").replace("\\\r\n", " ");
    let trimmed = collapsed.trim().trim_start_matches("$ ");
    let trimmed = trimmed
        .strip_prefix("curl ")
        .or_else(|| trimmed.strip_prefix("curl"))
        .unwrap_or(trimmed)
        .trim();
    let tokens = curl_tokens(shell_words::split(trimmed).ok()?);
    if tokens.is_empty() {
        return None;
    }

    let mut method = String::new();
    let mut url = String::new();
    let mut headers: Vec<KvPair> = Vec::new();
    let mut data_pieces: Vec<String> = Vec::new();
    let mut data_urlencoded: Vec<KvPair> = Vec::new();
    let mut basic_user: Option<String> = None;
    let mut basic_pass: Option<String> = None;
    let mut timeout_ms: Option<u64> = None;
    let mut follow_redirects = false;
    let mut force_get = false;
    let mut multipart: Vec<MultipartRow> = Vec::new();
    let mut url_query: Vec<String> = Vec::new();
    let mut head = false;

    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].clone();
        let next = || tokens.get(i + 1).cloned();
        match tok.as_str() {
            "--url" => {
                if let Some(v) = next() {
                    if url.is_empty() {
                        url = v;
                    }
                    i += 2;
                    continue;
                }
            }
            "--url-query" => {
                if let Some(v) = next() {
                    url_query.push(v);
                    i += 2;
                    continue;
                }
            }
            "-b" | "--cookie" => {
                // A file name (no `=`) is a cookie jar to read: nothing to send.
                if let Some(v) = next() {
                    if v.contains('=') {
                        headers.push(KvPair {
                            key: "Cookie".into(),
                            value: v,
                            enabled: true,
                            secret: false,
                        });
                    }
                    i += 2;
                    continue;
                }
            }
            "--oauth2-bearer" => {
                if let Some(v) = next() {
                    headers.push(KvPair {
                        key: "Authorization".into(),
                        value: format!("Bearer {v}"),
                        enabled: true,
                        secret: false,
                    });
                    i += 2;
                    continue;
                }
            }
            "-U" | "--proxy-user" => {
                if let Some(v) = next() {
                    use base64::Engine as _;
                    headers.push(KvPair {
                        key: "Proxy-Authorization".into(),
                        value: format!(
                            "Basic {}",
                            base64::engine::general_purpose::STANDARD.encode(v.as_bytes())
                        ),
                        enabled: true,
                        secret: false,
                    });
                    i += 2;
                    continue;
                }
            }
            "-I" | "--head" => {
                head = true;
                i += 1;
                continue;
            }
            "-X" | "--request" => {
                if let Some(v) = next() {
                    method = v.to_uppercase();
                    i += 2;
                    continue;
                }
            }
            "-H" | "--header" => {
                if let Some(v) = next() {
                    if let Some((k, v)) = v.split_once(':') {
                        headers.push(KvPair {
                            key: k.trim().to_string(),
                            value: v.trim().to_string(),
                            enabled: true,
                            secret: false,
                        });
                    }
                    i += 2;
                    continue;
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                if let Some(v) = next() {
                    data_pieces.push(v);
                    i += 2;
                    continue;
                }
            }
            "--data-urlencode" => {
                if let Some(v) = next() {
                    if let Some((k, val)) = v.split_once('=') {
                        data_urlencoded.push(KvPair {
                            key: k.to_string(),
                            value: val.to_string(),
                            enabled: true,
                            secret: false,
                        });
                    }
                    i += 2;
                    continue;
                }
            }
            "--json" => {
                // curl 7.82+: shorthand for `-d <body> -H Content-Type:application/json`.
                if let Some(v) = next() {
                    data_pieces.push(v);
                    headers.push(KvPair {
                        key: "Content-Type".into(),
                        value: "application/json".into(),
                        enabled: true,
                        secret: false,
                    });
                    i += 2;
                    continue;
                }
            }
            "-F" | "--form" => {
                if let Some(v) = next() {
                    if let Some((k, val)) = v.split_once('=') {
                        let file = val.strip_prefix('@');
                        multipart.push(MultipartRow {
                            enabled: true,
                            name: k.to_string(),
                            value: file.unwrap_or(val).to_string(),
                            is_file: file.is_some(),
                            content_type: String::new(),
                        });
                    }
                    i += 2;
                    continue;
                }
            }
            "-u" | "--user" => {
                if let Some(v) = next() {
                    if let Some((u, p)) = v.split_once(':') {
                        basic_user = Some(u.to_string());
                        basic_pass = Some(p.to_string());
                    } else {
                        basic_user = Some(v);
                    }
                    i += 2;
                    continue;
                }
            }
            "-G" | "--get" => {
                force_get = true;
                i += 1;
                continue;
            }
            "-L" | "--location" | "--location-trusted" => {
                follow_redirects = true;
                i += 1;
                continue;
            }
            "-m" | "--max-time" => {
                if let Some(v) = next() {
                    if let Ok(secs) = v.parse::<f64>() {
                        timeout_ms = Some((secs * 1000.0) as u64);
                    }
                    i += 2;
                    continue;
                }
            }
            "-A" | "--user-agent" => {
                if let Some(v) = next() {
                    headers.push(KvPair {
                        key: "User-Agent".into(),
                        value: v,
                        enabled: true,
                        secret: false,
                    });
                    i += 2;
                    continue;
                }
            }
            "-e" | "--referer" => {
                if let Some(v) = next() {
                    headers.push(KvPair {
                        key: "Referer".into(),
                        value: v,
                        enabled: true,
                        secret: false,
                    });
                    i += 2;
                    continue;
                }
            }
            // Flags we silently accept and ignore.
            t if CURL_NO_ARG.contains(&t) => {
                i += 1;
                continue;
            }
            _ => {}
        }

        // Treat anything starting with `-` we don't recognise as
        // option-with-arg (skip both); plain tokens that look like a
        // URL go to `url`.
        if tok.starts_with("--") || (tok.starts_with('-') && tok.len() > 1) {
            // Accept unknown long flags with =value form too.
            if tok.contains('=') {
                i += 1;
                continue;
            }
            i += 2;
            continue;
        }
        if url.is_empty() {
            url = tok;
        }
        i += 1;
    }

    if url.is_empty() {
        return None;
    }
    if !url_query.is_empty() {
        let sep = if url.contains('?') { '&' } else { '?' };
        url = format!("{url}{sep}{}", url_query.join("&"));
    }
    if head && method.is_empty() {
        method = "HEAD".into();
    }

    // Split url into base + query string so we get `params`.
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b.to_string(), q.to_string()),
        None => (url.clone(), String::new()),
    };
    let mut params: Vec<KvPair> = Vec::new();
    if !query.is_empty() {
        for piece in query.split('&') {
            let (k, v) = piece.split_once('=').unwrap_or((piece, ""));
            params.push(KvPair {
                key: urlencoding_decode(k),
                value: urlencoding_decode(v),
                enabled: true,
                secret: false,
            });
        }
    }

    let body_text = if data_pieces.is_empty() {
        None
    } else {
        Some(data_pieces.join("&"))
    };

    // Method defaulting: explicit -X wins. With data and no -X → POST.
    // -G with data → GET (data goes into the query string).
    if method.is_empty() {
        if force_get {
            method = "GET".into();
        } else if body_text.is_some() || !data_urlencoded.is_empty() || !multipart.is_empty() {
            method = "POST".into();
        } else {
            method = "GET".into();
        }
    }
    // -G converts data into params.
    let mut data_for_body = body_text;
    if force_get {
        if let Some(b) = data_for_body.take() {
            for piece in b.split('&') {
                let (k, v) = piece.split_once('=').unwrap_or((piece, ""));
                params.push(KvPair {
                    key: urlencoding_decode(k),
                    value: urlencoding_decode(v),
                    enabled: true,
                    secret: false,
                });
            }
        }
        for p in data_urlencoded.drain(..) {
            params.push(p);
        }
    }
    // Pull Content-Type out of headers for the body kind hint.
    let body_content_type = headers
        .iter()
        .find(|h| h.key.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.clone());
    let body_kind = body_content_type.as_deref().map(|ct| {
        if ct.contains("application/json") {
            BodyKind::Json
        } else if ct.contains("application/x-www-form-urlencoded") {
            BodyKind::Raw // form-encoded is rendered as Raw text by curl semantics
        } else {
            BodyKind::Raw
        }
    });

    Some(ParsedCurl {
        method,
        url: base,
        params,
        headers,
        body: data_for_body,
        body_content_type,
        body_form: if data_urlencoded.is_empty() {
            None
        } else {
            Some(data_urlencoded)
        },
        body_kind,
        basic_user,
        basic_pass,
        timeout_ms,
        follow_redirects,
        multipart,
    })
}

fn urlencoding_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'+' {
            out.push(' ');
            i += 1;
        } else if b == b'%' && i + 2 < bytes.len() {
            let hi = hex_digit(bytes[i + 1]);
            let lo = hex_digit(bytes[i + 2]);
            match (hi, lo) {
                (Some(h), Some(l)) => {
                    out.push(((h << 4) | l) as char);
                    i += 3;
                }
                _ => {
                    out.push(b as char);
                    i += 1;
                }
            }
        } else {
            out.push(b as char);
            i += 1;
        }
    }
    out
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// If `cursor` falls inside (or immediately after the closing `}}` of)
/// a `{{name}}` substring of `text`, return the trimmed `name`.
/// Whitespace inside the braces (`{{ name }}`) is tolerated — kludge's
/// `apply_vars` is strict, but it's nice to surface the hover for the
/// common-typo case so the user can see what they meant.
fn var_at_cursor(text: &str, cursor: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let start = i;
            let mut j = i + 2;
            let mut found = false;
            while j + 1 <= bytes.len() {
                if j + 1 < bytes.len() && bytes[j] == b'}' && bytes[j + 1] == b'}' {
                    let end = j + 2;
                    if cursor >= start && cursor <= end {
                        let name = text.get(start + 2..j)?.trim();
                        if !name.is_empty() {
                            return Some(name.to_string());
                        }
                    }
                    i = end;
                    found = true;
                    break;
                }
                j += 1;
            }
            if !found {
                break;
            }
            continue;
        }
        i += 1;
    }
    None
}

/// The keys every area of the HTTP tab answers (`hints` leads with them;
/// the Here section puts them after the area's own).
const HTTP_GLOBAL_HINTS: &[(&str, &str)] = &[
    ("] / [", "next / previous area"),
    ("gt/gT", "request tab"),
    ("x", "close tab"),
    ("s", "send"),
    ("S", "save"),
    ("A", "+coll"),
    ("v", "+profile"),
    ("E", "profiles"),
    ("Y/y...", "yank url/parts"),
    ("yc", "copy as curl"),
    ("yC", "copy as code"),
    ("gr", "runner results"),
];

/// The URL bar's / request pane's row for `I`.
const IMPORT_CURL_KEY_HERE: (&str, &str) =
    ("I", "import curl (a flow when it matches a saved request)");

/// Where a "Here" section's rows come from.
enum HttpHere {
    /// A fixed table with full descriptions.
    Table(&'static [kludge_tab_api::HereKey]),
    /// The area's dynamic `hints` (sub-tab / body kind), then the globals.
    Pane,
    /// A popup / editor's `hints` as they are.
    State,
}

/// The sidebar's Profiles list (the brief's hint row, exactly).
const HTTP_PROFILES_LIST_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "Enter",
        "app",
        "Make the profile under the cursor this session's app profile (@)",
    ),
    (
        "s",
        "http-only",
        "Pin it for {{KEY}} in this tab only (*); the app profile stays",
    ),
    (
        "=",
        "follow",
        "Un-pin: {{KEY}} follows the app profile again",
    ),
    (
        "n",
        "new",
        "A new profile (lowercase, with the empty cloud keys)",
    ),
    ("l", "edit", "Edit its vars in the grid below"),
];

/// The Collections tree.
const HTTP_TREE_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Rows of the tree"),
    (
        "Enter",
        "open / run",
        "A request: open it in its tab; a collection / folder: run it (y/n)",
    ),
    (
        "l / o",
        "open / fold",
        "Open a request; fold / unfold a collection or folder",
    ),
    (
        "h",
        "fold / parent",
        "Fold the open collection / folder, else go to the parent row",
    ),
    (
        "zR / zM / za",
        "open all / close all / fold",
        "Open / close every collection and folder; fold the row ([http] tree_start: how it starts)",
    ),
    (
        "n / N",
        "+request / +folder",
        "A new request / folder in the cursor's folder",
    ),
    (
        "c / r / m / d",
        "clone / rename / move / delete",
        "The request (or folder / collection) at the cursor",
    ),
    ("J / K", "reorder", "Swap with the next / previous sibling"),
    (
        "y / p",
        "yank / paste",
        "Yank the request; paste it at the cursor",
    ),
    (
        "a",
        "save here",
        "Save the working request as a new one in this folder",
    ),
    (
        "e",
        "settings",
        "The collection / folder's inherited auth, headers and vars as .bru text",
    ),
    ("v", "vars", "The collection's vars grid"),
    (
        "I / X",
        "import / export",
        "Import: a picker of the clipboard's curl (a flow when it matches a saved request) or a file or folder (Bruno / Postman / OpenAPI / Insomnia / HAR / curl); export as a Bruno folder, Postman v2.1, OpenAPI 3 or hurl (a picker, then the path)",
    ),
    ("R", "re-read", "Re-read a linked collection"),
    (
        "C",
        "cookies",
        "The HTTP profile's cookie jar (the sidebar's Cookies view)",
    ),
    (
        "H / L",
        "views",
        "Previous / next sidebar view: Collections, Profiles, Cookies",
    ),
];

/// The sidebar's Cookies view (the HTTP profile's jar).
const HTTP_COOKIES_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k  g / G", "move", "The cookies, by domain, path and name"),
    (
        "v",
        "reveal",
        "Show / mask the values (masked again when you leave)",
    ),
    (
        "e / Enter",
        "edit",
        "Edit the cookie: name, value, domain, path, expiry, secure, http only",
    ),
    ("n", "new", "Add a cookie to the jar"),
    ("d", "delete", "Delete the cookie under the cursor"),
    ("D", "clear domain", "Delete every cookie of its domain"),
    ("X", "clear jar", "Delete every cookie of the profile (y confirms)"),
    (
        "H / L",
        "views",
        "Previous / next sidebar view: Collections, Profiles, Cookies",
    ),
    ("Esc", "collections", "Back to the Collections view"),
];

/// The history overlay (`'`).
const HTTP_HISTORY_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k  g / G", "move", "The sends, newest first"),
    (
        "/",
        "search",
        "Search method, URL, status, date, request and collection (every word must match; filters as you type, Enter keeps it)",
    ),
    (
        "f",
        "collection",
        "Show one collection's sends; again for the next, then all",
    ),
    (
        "Enter / l",
        "load",
        "Load the request and its response into the request tab",
    ),
    ("d", "delete", "Delete the entry"),
    ("X", "clear", "Clear the whole history (y confirms)"),
    (
        "Esc",
        "clear / close",
        "Clear the search and the filter, then close",
    ),
    ("q / '", "close", "Close the history"),
];

/// The response diff (`D` on the response).
const HTTP_DIFF_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k  g / G  PgUp PgDn", "move", "The diff's rows"),
    ("n / N", "hunk", "Next / previous hunk"),
    (
        "< / >",
        "source",
        "Diff against the previous / next response of the picker's list",
    ),
    ("D", "swap", "Swap the two sides"),
    ("f", "full size", "The diff over the whole tab"),
    ("q / Esc", "back", "Back to the response"),
];

/// The response pane.
const HTTP_RESPONSE_HERE: &[kludge_tab_api::HereKey] = &[
    ("Tab / H / L", "sub-tab", "Body / Headers / Cookies / Logs"),
    (
        "h j k l  w b e  0 ^ $",
        "move",
        "vim motions over the body (W B E too; counts: 3j)",
    ),
    (
        "gg G  { }  %  PgUp PgDn  zz",
        "jump",
        "Top / bottom, paragraphs, the matching bracket, a page, centre",
    ),
    (
        "za zM zR  zh zl",
        "fold",
        "Toggle the fold / close all / open all (JSON); scroll sideways",
    ),
    (
        "/ ? n N",
        "search",
        "Search the body forward / back; next / previous hit",
    ),
    (
        "v V y  yy  Y  yh yc",
        "copy",
        "Select chars / lines and copy; the line; the body; the headers; as curl",
    ),
    (
        "f",
        "full size",
        "The response over the whole tab (f / q / Esc back)",
    ),
    (
        "o",
        "editor",
        "Open the body in the Editor as a scratch buffer",
    ),
    ("s", "save body", "Write the body to a file"),
    (".", "JSON filter", "Show the value at a path (.a.b[0])"),
    (
        "x",
        "extract",
        "Save the value under the cursor as a profile var",
    ),
    (
        "+ / D",
        "example / diff",
        "Save as an example / diff against a picker of this request's last 20 responses (history) and its examples",
    ),
    (
        "yC",
        "copy as code",
        "Copy the request as fetch, Python requests, HTTPie, Go net/http, Rust reqwest or hurl",
    ),
    ("Esc", "stop", "Stop a streaming response"),
];

/// The body / script editor (the vim buffer over the request pane).
const HTTP_BODY_EDIT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "vim keys",
        "edit",
        "The shared vim buffer, highlighted for the body kind",
    ),
    (
        ":w",
        "apply",
        "Write the text into the field (JSON is checked, saved anyway)",
    ),
    (":wq / :x", "apply + close", "Write and close"),
    ("=", "format", "Re-indent JSON (normal mode)"),
    ("q / Esc / :q", "close", "Close when clean"),
    (":q!", "discard", "Close, dropping the edits"),
];

/// The profile's raw `.env` text.
const HTTP_RAW_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "vim keys",
        "edit",
        "Both parts under # [http] / # [env] markers",
    ),
    (
        ":w / :wq",
        "save",
        "Parse and save (bad lines refused by number) / and close",
    ),
    ("q / Esc / :q", "close", "Close when clean"),
    (":q!", "discard", "Close, dropping the edits"),
];

/// A collection / folder run's results.
const HTTP_RUNNER_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k  g / G", "move", "The steps of the run"),
    ("Enter", "open", "The step's request and response"),
    (
        "H / L",
        "older / newer",
        "The previous / next run (the last 20 are kept)",
    ),
    (
        "Esc",
        "stop / close",
        "Stop a running run, else close the view",
    ),
    (
        "s",
        "save report",
        "Write the run as JUnit XML (.xml) or JSON (.json)",
    ),
    ("q", "close", "Close the view (gr reopens it)"),
];

/// The Profiles grid (the shared profile editor) plus the host's keys.
const HTTP_PROFILES_GRID_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "The profile's vars ([http] and [env])"),
    ("Enter", "edit", "Edit the value; on a header, fold"),
    (
        "a / d",
        "add / delete",
        "Add a var under the section / delete it (y confirms)",
    ),
    (
        "y / p",
        "yank / paste",
        "Yank the value / paste a value or .env lines",
    ),
    (
        "V / S / v",
        "range / secret / reveal",
        "Range, toggle secret, reveal the value",
    ),
    ("I / E", "import / export", "A .env file in / out"),
    (
        "w / r",
        "save / revert",
        "Save the grid's edits / drop them",
    ),
    ("R", "raw", "Raw .env text (# [http] / # [env])"),
    ("h / Esc", "list", "Back to the profile list"),
];

fn apply_vars(input: &str, vars: &BTreeMap<String, String>) -> String {
    // Iterate so values may reference other variables. Capped to keep
    // accidental cycles (`{{a}} = {{b}}; {{b}} = {{a}}`) from looping
    // forever; nested two-three levels deep is the realistic case.
    let mut prev = input.to_string();
    for _ in 0..8 {
        let mut next = prev.clone();
        for (k, v) in vars {
            let pat = format!("{{{{{}}}}}", k);
            next = next.replace(&pat, v);
        }
        if next == prev {
            return next;
        }
        prev = next;
    }
    prev
}

fn load_collections(kv: &dyn KvStore) -> Vec<Collection> {
    let mut out: Vec<Collection> = Vec::new();
    let mut legacy_default: Option<Collection> = None;
    let mut legacy_keys: Vec<Vec<u8>> = Vec::new();

    for (k, v) in kv.iter(TREE_COLLECTIONS, 0, usize::MAX).unwrap_or_default() {
        if let Ok(mut c) = serde_json::from_slice::<Collection>(&v)
            && !c.name.is_empty()
        {
            c.normalize();
            out.push(c);
            continue;
        }
        if let Ok(r) = serde_json::from_slice::<SavedRequest>(&v) {
            let bucket = legacy_default.get_or_insert_with(|| Collection {
                name: "default".into(),
                ..Collection::default()
            });
            bucket.requests.push(r);
            legacy_keys.push(k);
        }
    }

    if let Some(def) = legacy_default {
        for k in legacy_keys {
            let _ = kv.delete(TREE_COLLECTIONS, &k);
        }
        if let Ok(bytes) = serde_json::to_vec(&def) {
            let _ = kv.put(TREE_COLLECTIONS, def.name.as_bytes(), &bytes);
        }
        if !out.iter().any(|c| c.name == def.name) {
            out.push(def);
        }
        let _ = kv.flush();
    }

    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

// ---- send pipeline (runs on tokio runtime thread) -----------------------

/// Everything one send needs, snapshotted off the tab (a request tab's
/// send, or one step of a runner).
#[derive(Clone)]
struct SendJob {
    state: WorkingState,
    cookies: Vec<(String, String)>,
    conn: conn::Conn,
    env_name: String,
    env_vars: BTreeMap<String, String>,
    /// Pre-request scripts in Bruno's order (collection, folders outer to
    /// inner, the request).
    pre: Vec<scripts::Segment>,
    /// Post-response scripts (the request, folders inner to outer, the
    /// collection), then the tests blocks in the same order.
    post: Vec<scripts::Segment>,
    /// `vars:post-response`: `(name, res.path or text)`.
    vars_post: Vec<(String, String)>,
    child_env: Vec<(String, String)>,
    /// The Assert sub-tab's text.
    checks: String,
    /// The request's name (`req.getName()`; the runner's `setNextRequest`).
    name: String,
    /// `bru.cwd()`: a linked collection's folder, else the session's.
    cwd: String,
    /// Where `state.auth` came from.
    auth_src: AuthSrc,
    /// The request's token preset, resolved against the session's HTTP
    /// profile (`Err`: why it can't run - the send fails with it).
    preset: Option<Result<kludge_oauth::PresetConfig, String>>,
    /// The store, for the shared token cache (`http/oauth_tokens`).
    kv: Arc<dyn KvStore>,
}

/// Run `job` and send its result; a streamed body's head and chunks go
/// ahead of it on the same channel.
async fn run_send_pipeline(tx: mpsc::Sender<SendMsg>, job: SendJob) {
    let msg = execute(job, Some(&tx)).await;
    let _ = tx.send(msg);
}

/// A `vars:post-response` value: a `res.` path's value (a string as is,
/// anything else as JSON; nothing found = ""), else the text itself (a
/// JSON string unquoted).
fn post_var_value(expr: &str, r: &asserts::Resp) -> String {
    let e = expr.trim();
    if e.starts_with("res.") {
        return match asserts::res_value(e, r) {
            Some(serde_json::Value::String(s)) => s,
            Some(v) => v.to_string(),
            None => String::new(),
        };
    }
    match serde_json::from_str::<serde_json::Value>(e) {
        Ok(serde_json::Value::String(s)) => s,
        _ => e.to_string(),
    }
}

/// The pre-request scripts, the token check, the send, the post-response
/// vars, scripts and tests, and the checks. `stream` gets a chunked / SSE
/// body as it arrives (`stream.rs`).
async fn execute(job: SendJob, stream: Option<&mpsc::Sender<SendMsg>>) -> SendMsg {
    let SendJob {
        mut state,
        cookies,
        mut conn,
        env_name,
        mut env_vars,
        pre,
        post,
        vars_post,
        child_env,
        checks,
        name,
        cwd,
        auth_src,
        preset,
        kv,
    } = job;
    let mut env_updates: Vec<(String, String)> = Vec::new();
    let mut flow = scripts::Flow::Next;

    let mut pre_log = ScriptOutput::default();
    for (lang, segs) in scripts::groups(&pre) {
        let ctx = scripts::context(&scripts::CtxIn {
            phase: "pre",
            name: &name,
            env_name: &env_name,
            env_vars: &env_vars,
            state: &state,
            timeout_ms: conn.timeout_ms,
            cwd: &cwd,
            res: None,
        });
        let raw = scripts::run_group(lang, &segs, &ctx, &child_env).await;
        let (shown, m) = scripts::parse_output(&raw.stdout);
        pre_log.add(lang, &raw, &shown, m.is_some());
        if let Some(m) = m {
            flow = flow.after(&m);
            let skip = m.skip_request;
            apply_mutations_pre(&mut state, &mut env_vars, &mut env_updates, &mut conn, m);
            if skip {
                return SendMsg::Error {
                    message: "skipped by the script (bru.runner.skipRequest)".into(),
                    pre_log,
                    post_log: ScriptOutput::default(),
                    env_updates,
                    oauth: None,
                    preset: None,
                    flow,
                };
            }
        }
    }

    // `{{$uuid}}` and friends: a fresh value per send.
    dynvars::expand_send(&mut state, &mut env_vars);

    // A token preset replaces the request's auth: its token (cached, or
    // fetched now) goes out as `Bearer`. Without a token there is no
    // point sending, so a failure fails the send.
    let mut oauth = None;
    let mut preset_out = None;
    if let Some(p) = preset {
        let fetched = match p {
            Ok(cfg) => oauth::preset_token(&cfg, kv.clone(), false)
                .await
                .map_err(|e| format!("preset {}: {e}", cfg.name())),
            Err(e) => Err(e),
        };
        match fetched {
            Ok((token, out)) => {
                state.auth = Auth {
                    kind: AuthKind::OAuth2,
                    oauth: OAuth2State {
                        access_token: token,
                        ..OAuth2State::default()
                    },
                    ..Auth::default()
                };
                preset_out = Some(out);
            }
            Err(message) => {
                return SendMsg::Error {
                    message,
                    pre_log,
                    post_log: ScriptOutput::default(),
                    env_updates,
                    oauth: None,
                    preset: None,
                    flow,
                };
            }
        }
    } else if state.auth.kind == AuthKind::OAuth2 {
        // The request's tokens only when they are this profile's user's
        // (`own_tokens`); then, about to expire or not ours: another
        // send's cached one for the same config, else refreshed here,
        // before the send.
        let (res, _) = oauth::fresh_manual(&state.auth.oauth, &env_vars, kv.clone()).await;
        state.auth.oauth = oauth::own_tokens(&state.auth.oauth, &env_vars);
        match res {
            Ok(Some(r)) => {
                r.apply(&mut state.auth.oauth);
                oauth = Some((auth_src.clone(), Ok(r)));
            }
            Ok(None) => {}
            Err(e) => oauth = Some((auth_src.clone(), Err(e))),
        }
    }

    let send_outcome = perform_send(&state, &env_vars, &cookies, &conn, stream).await;

    match send_outcome {
        Ok(resp) => {
            let DoneResponseRaw {
                url,
                elapsed_ms,
                status,
                status_text,
                headers,
                body,
                truncated,
                size_bytes,
                doc,
            } = resp;
            let r = asserts::Resp {
                status,
                time_ms: elapsed_ms,
                size: size_bytes,
                headers: &headers,
                body: &body,
            };

            // `vars:post-response`, before the post scripts (Bruno's order).
            for (k, expr) in &vars_post {
                let v = post_var_value(expr, &r);
                env_vars.insert(k.clone(), v.clone());
                env_updates.push((k.clone(), v));
            }

            let mut post_log = ScriptOutput::default();
            let mut tests: Vec<scripts::ShimTest> = Vec::new();
            for (lang, segs) in scripts::groups(&post) {
                let ctx = scripts::context(&scripts::CtxIn {
                    phase: "post",
                    name: &name,
                    env_name: &env_name,
                    env_vars: &env_vars,
                    state: &state,
                    timeout_ms: conn.timeout_ms,
                    cwd: &cwd,
                    res: Some(scripts::ResCtx {
                        status,
                        status_text: &status_text,
                        headers: &headers,
                        body: &body,
                        time_ms: elapsed_ms,
                    }),
                });
                let raw = scripts::run_group(lang, &segs, &ctx, &child_env).await;
                let (shown, m) = scripts::parse_output(&raw.stdout);
                post_log.add(lang, &raw, &shown, m.is_some());
                if let Some(mut m) = m {
                    flow = flow.after(&m);
                    tests.append(&mut m.tests);
                    for (k, v) in m.set_vars {
                        env_vars.insert(k.clone(), v.clone());
                        env_updates.push((k, v));
                    }
                }
            }
            // The checks, here on the worker; then the script tests.
            let mut checks = asserts::run(&checks, &r);
            checks.extend(tests.into_iter().map(|t| asserts::Outcome {
                line: format!("{}{}", asserts::TEST_PREFIX, t.name),
                pass: t.pass,
                detail: t.message,
            }));

            let final_resp = DoneResponse {
                method: state.method.clone(),
                url,
                status,
                status_text,
                headers,
                body,
                truncated,
                elapsed_ms,
                size_bytes,
                doc,
                checks,
                stopped: false,
                history_ts: None,
            };
            SendMsg::Done {
                response: final_resp,
                pre_log,
                post_log,
                env_updates,
                oauth,
                preset: preset_out,
                flow,
            }
        }
        Err(message) => SendMsg::Error {
            message,
            pre_log,
            post_log: ScriptOutput::default(),
            env_updates,
            oauth,
            preset: preset_out,
            flow,
        },
    }
}

#[derive(Clone)]
struct WorkingState {
    method: String,
    url: String,
    headers: Vec<KvPair>,
    params: Vec<KvPair>,
    body: String,
    body_kind: BodyKind,
    body_content_type: String,
    /// Only meaningful when `body_kind == GraphQL`. Parsed on send;
    /// invalid JSON yields an error before the request fires.
    body_variables: String,
    body_form: Vec<KvPair>,
    body_multipart: Vec<MultipartRow>,
    auth: Auth,
}

struct DoneResponseRaw {
    /// The request's URL exactly as it went on the wire: `{{VARS}}`
    /// resolved, the Params rows (and a query API key) in its query - what
    /// history records (masked only when shown).
    url: String,
    /// From the request going out to the last byte.
    elapsed_ms: u128,
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
    body: String,
    truncated: bool,
    size_bytes: usize,
    doc: Arc<response::RespDoc>,
}

/// The `Authorization` answering a Digest / NTLM `401` (`resp`'s
/// `WWW-Authenticate`), for the request `method uri`; `None` when the
/// auth isn't one of those or the challenge can't be answered.
fn second_round_auth(
    auth: &Auth,
    env_vars: &BTreeMap<String, String>,
    headers: &reqwest::header::HeaderMap,
    method: &str,
    uri: &str,
) -> Option<String> {
    let values: Vec<&str> = headers
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let user = apply_vars(&auth.basic_username, env_vars);
    let pass = apply_vars(&auth.basic_password, env_vars);
    match auth.kind {
        AuthKind::Digest => {
            let c = auth::digest::challenges(&values).into_iter().next()?;
            let (_, header) =
                auth::digest::authorization(&c, &user, &pass, method, uri, &auth::digest::cnonce());
            Some(header)
        }
        AuthKind::Ntlm => {
            use base64::{Engine, engine::general_purpose::STANDARD as B64};
            let raw = auth::ntlm::challenge_in(&values)?;
            let ch = auth::ntlm::parse_challenge(&raw).ok()?;
            let domain = apply_vars(&auth.ntlm_domain, env_vars);
            let t3 = auth::ntlm::authenticate(
                &ch,
                &user,
                &pass,
                &domain,
                auth::random_bytes::<8>(),
                auth::ntlm::filetime_now(),
            );
            Some(format!("NTLM {}", B64.encode(t3)))
        }
        _ => None,
    }
}

/// Execute `req` on `client` within `deadline` (the send's timeout).
async fn execute_by(
    client: &reqwest::Client,
    req: reqwest::Request,
    deadline: Option<tokio::time::Instant>,
    timeout_ms: u64,
) -> Result<reqwest::Response, String> {
    let exec = client.execute(req);
    match deadline {
        Some(d) => tokio::time::timeout_at(d, exec)
            .await
            .map_err(|_| format!("request: timed out after {timeout_ms} ms"))?,
        None => exec.await,
    }
    .map_err(|e| format!("request: {e}"))
}

async fn perform_send(
    state: &WorkingState,
    env_vars: &BTreeMap<String, String>,
    cookies_to_send: &[(String, String)],
    conn: &conn::Conn,
    stream: Option<&mpsc::Sender<SendMsg>>,
) -> Result<DoneResponseRaw, String> {
    let client = conn.client()?;
    // NTLM opens with its type 1; SigV4 signs what was built.
    let first_auth = (state.auth.kind == AuthKind::Ntlm).then(|| {
        use base64::{Engine, engine::general_purpose::STANDARD as B64};
        format!("NTLM {}", B64.encode(auth::ntlm::negotiate()))
    });
    let aws = match state.auth.kind {
        AuthKind::AwsV4 => Some(auth::AwsKeys::of(&state.auth, env_vars)?),
        _ => None,
    };
    let mut req = build_request(&client, state, env_vars, cookies_to_send, first_auth).await?;
    if let Some(k) = &aws {
        auth::sign_aws(
            &mut req,
            k,
            &kludge_sigv4::AmzTime::at(std::time::SystemTime::now()),
        )?;
    }
    let method = req.method().as_str().to_string();
    let sent_url = req.url().to_string();
    let uri = match req.url().query() {
        Some(q) => format!("{}?{q}", req.url().path()),
        None => req.url().path().to_string(),
    };
    // The timeout bounds the headers and (unless it streams as SSE) the
    // body; the client itself only bounds the connect.
    // The clock starts here: a client build (TLS roots, once) is not the
    // server's time.
    let started = Instant::now();
    let deadline = (conn.timeout_ms > 0)
        .then(|| tokio::time::Instant::now() + std::time::Duration::from_millis(conn.timeout_ms));
    let timed_out = || format!("request: timed out after {} ms", conn.timeout_ms);
    let mut resp = execute_by(&client, req, deadline, conn.timeout_ms).await?;
    // Digest / NTLM: one more round answering the challenge.
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED
        && let Some(header) =
            second_round_auth(&state.auth, env_vars, resp.headers(), &method, &uri)
    {
        // Read the 401's body so its connection (NTLM's) goes back to the
        // pool for the next request.
        let drain = resp.bytes();
        let _ = match deadline {
            Some(d) => tokio::time::timeout_at(d, drain).await.ok(),
            None => Some(drain.await),
        };
        let req2 = build_request(&client, state, env_vars, cookies_to_send, Some(header)).await?;
        resp = execute_by(&client, req2, deadline, conn.timeout_ms).await?;
    }
    read_response(resp, sent_url, started, deadline, timed_out, stream).await
}

/// The request `state` describes with `env_vars` applied: the method,
/// URL, query, auth headers (`auth_header` - a Digest / NTLM round's -
/// replaces any), the cookie jar, the headers and the body.
async fn build_request(
    client: &reqwest::Client,
    state: &WorkingState,
    env_vars: &BTreeMap<String, String>,
    cookies_to_send: &[(String, String)],
    auth_header: Option<String>,
) -> Result<reqwest::Request, String> {
    // GraphQL body kind always POSTs — the user's method picker is
    // ignored for the wire request. Keeps the picker non-modal:
    // they can flip back to JSON / Raw without first changing the
    // method.
    let effective_method = if state.body_kind == BodyKind::GraphQL {
        "POST"
    } else {
        state.method.as_str()
    };
    let parsed_method = effective_method
        .parse::<reqwest::Method>()
        .map_err(|e| format!("bad method: {e}"))?;
    let final_url = apply_vars(&state.url, env_vars);
    let mut req_b = client.request(parsed_method, &final_url);

    // params (query string)
    let mut pairs: Vec<(String, String)> = state
        .params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| (apply_vars(&p.key, env_vars), apply_vars(&p.value, env_vars)))
        .collect();

    // auth — applied first so user headers can override.
    let mut auth_headers: Vec<(String, String)> = Vec::new();
    match state.auth.kind {
        // `Inherit` was resolved by `inherit::effective`; left over = none.
        AuthKind::None | AuthKind::Inherit => {}
        AuthKind::Bearer => {
            let token = apply_vars(&state.auth.bearer_token, env_vars);
            if !token.is_empty() {
                auth_headers.push(("Authorization".into(), format!("Bearer {token}")));
            }
        }
        AuthKind::Basic => {
            use base64::{engine::general_purpose::STANDARD as B64, Engine};
            let user = apply_vars(&state.auth.basic_username, env_vars);
            let pass = apply_vars(&state.auth.basic_password, env_vars);
            if !user.is_empty() || !pass.is_empty() {
                let creds = format!("{user}:{pass}");
                auth_headers.push((
                    "Authorization".into(),
                    format!("Basic {}", B64.encode(creds)),
                ));
            }
        }
        AuthKind::ApiKey => {
            let name = apply_vars(&state.auth.api_key_name, env_vars);
            let value = apply_vars(&state.auth.api_key_value, env_vars);
            if !name.is_empty() {
                match state.auth.api_key_in {
                    ApiKeyLocation::Header => auth_headers.push((name, value)),
                    ApiKeyLocation::Query => pairs.push((name, value)),
                }
            }
        }
        AuthKind::OAuth2 => {
            let token = apply_vars(&state.auth.oauth.access_token, env_vars);
            if !token.is_empty() {
                auth_headers.push(("Authorization".into(), format!("Bearer {token}")));
            }
        }
        // Their headers come from the challenge round (`auth_header`) or
        // the signer, after the build.
        AuthKind::Digest | AuthKind::Ntlm | AuthKind::AwsV4 => {}
    }
    if let Some(h) = auth_header {
        auth_headers.push(("Authorization".into(), h));
    }

    if !pairs.is_empty() {
        req_b = req_b.query(&pairs);
    }
    for (k, v) in &auth_headers {
        req_b = req_b.header(k, v);
    }

    // Cookie jar — skip when the user already set their own Cookie header.
    let user_set_cookie = state
        .headers
        .iter()
        .any(|h| h.enabled && h.key.eq_ignore_ascii_case("cookie"));
    if !user_set_cookie && !cookies_to_send.is_empty() {
        let joined = cookies_to_send
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        req_b = req_b.header("cookie", joined);
    }

    for h in state.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
        let k = apply_vars(&h.key, env_vars);
        let v = apply_vars(&h.value, env_vars);
        req_b = req_b.header(&k, &v);
    }

    // body — kind drives Content-Type + payload.
    let user_set_content_type = state
        .headers
        .iter()
        .any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"));
    match state.body_kind {
        BodyKind::None => {}
        BodyKind::Raw => {
            if !state.body.is_empty() {
                let b = apply_vars(&state.body, env_vars);
                req_b = req_b.body(b);
            }
            if !user_set_content_type && !state.body_content_type.trim().is_empty() {
                req_b = req_b.header(
                    "content-type",
                    apply_vars(state.body_content_type.trim(), env_vars),
                );
            }
        }
        BodyKind::Json => {
            let b = apply_vars(&state.body, env_vars);
            req_b = req_b.body(b);
            if !user_set_content_type {
                req_b = req_b.header("content-type", "application/json");
            }
        }
        BodyKind::Form => {
            let pairs: Vec<(String, String)> = state
                .body_form
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
                .map(|p| (apply_vars(&p.key, env_vars), apply_vars(&p.value, env_vars)))
                .collect();
            let body = serde_urlencoded::to_string(&pairs).unwrap_or_default();
            req_b = req_b.body(body);
            if !user_set_content_type {
                req_b = req_b.header(
                    "content-type",
                    "application/x-www-form-urlencoded",
                );
            }
        }
        BodyKind::GraphQL => {
            // Wrap the query + parsed variables as the standard
            // GraphQL POST shape. An empty / blank variables field
            // sends `"variables": {}`; a non-JSON variables field
            // bails so the user sees the parse error instead of a
            // mysterious 4xx from the server.
            let query = apply_vars(&state.body, env_vars);
            let vars_raw = state.body_variables.trim();
            let variables: serde_json::Value = if vars_raw.is_empty() {
                serde_json::json!({})
            } else {
                let expanded = apply_vars(vars_raw, env_vars);
                serde_json::from_str(&expanded)
                    .map_err(|e| format!("graphql variables: invalid JSON: {e}"))?
            };
            let payload = serde_json::json!({
                "query": query,
                "variables": variables,
            });
            req_b = req_b.body(payload.to_string());
            if !user_set_content_type {
                req_b = req_b.header("content-type", "application/json");
            }
        }
        BodyKind::Multipart => {
            let mut form = reqwest::multipart::Form::new();
            for row in state
                .body_multipart
                .iter()
                .filter(|r| r.enabled && !r.name.is_empty())
            {
                let name = apply_vars(&row.name, env_vars);
                let value = apply_vars(&row.value, env_vars);
                if row.is_file {
                    let path = std::path::Path::new(&value);
                    let bytes = match tokio::fs::read(path).await {
                        Ok(b) => b,
                        Err(e) => {
                            return Err(format!(
                                "multipart: failed to read '{}': {}",
                                value, e
                            ));
                        }
                    };
                    let filename = path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "upload".to_string());
                    let mut part = reqwest::multipart::Part::bytes(bytes).file_name(filename);
                    let ct = apply_vars(row.content_type.trim(), env_vars);
                    let ct = if ct.is_empty() {
                        guess_mime_from_path(&value).to_string()
                    } else {
                        ct
                    };
                    part = part
                        .mime_str(&ct)
                        .map_err(|e| format!("multipart: bad content-type '{}': {}", ct, e))?;
                    form = form.part(name, part);
                } else {
                    form = form.text(name, value);
                }
            }
            req_b = req_b.multipart(form);
            // reqwest sets the multipart Content-Type with boundary itself.
        }
    }
    req_b.build().map_err(|e| format!("build: {e}"))
}

/// Read `resp`'s head and body (streamed to `stream` when it is an event
/// stream or still arriving unsized), laid out for the view.
async fn read_response(
    mut resp: reqwest::Response,
    url: String,
    started: Instant,
    deadline: Option<tokio::time::Instant>,
    timed_out: impl Fn() -> String,
    stream: Option<&mpsc::Sender<SendMsg>>,
) -> Result<DoneResponseRaw, String> {
    let status = resp.status();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                v.to_str().unwrap_or("<binary>").to_string(),
            )
        })
        .collect();
    let sse = stream::is_event_stream(&headers);
    let unsized_body = resp.content_length().is_none();
    let mut out = stream::BodyReader::new(RESPONSE_BODY_LIMIT);
    let head_at = Instant::now();
    let send_head = |tx: &mpsc::Sender<SendMsg>| {
        let _ = tx.send(SendMsg::Head {
            status: status.as_u16(),
            status_text: status.canonical_reason().unwrap_or("").to_string(),
            headers: headers.clone(),
            started,
        });
    };
    // An event stream shows its head at once and has no body deadline.
    if let Some(tx) = stream
        && sse
    {
        out.streaming = true;
        send_head(tx);
    }
    loop {
        let next = resp.chunk();
        let chunk = match deadline {
            Some(d) if !(sse && out.streaming) => tokio::time::timeout_at(d, next)
                .await
                .map_err(|_| timed_out())?,
            _ => next.await,
        }
        .map_err(|e| format!("body: {e}"))?;
        let Some(bytes) = chunk else { break };
        out.push(&bytes);
        if let Some(tx) = stream {
            if !out.streaming && unsized_body && head_at.elapsed() >= stream::STREAM_AFTER {
                out.streaming = true;
                send_head(tx);
            }
            // Nobody listening (the tab closed, the session ended): stop
            // reading - an event stream would otherwise never end.
            if out.streaming
                && let Some(text) = out.take_text()
                && tx.send(SendMsg::Chunk(text)).is_err()
            {
                return Err("stopped: nobody is reading the stream".into());
            }
        }
    }
    let size_bytes = out.total;
    let truncated = size_bytes > RESPONSE_BODY_LIMIT;
    let body = String::from_utf8_lossy(&out.bytes).into_owned();
    // Laid out here, on the worker: pretty JSON, line index, folds.
    let doc = Arc::new(response::RespDoc::build(&body, &headers));
    Ok(DoneResponseRaw {
        url,
        elapsed_ms: started.elapsed().as_millis(),
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or("").to_string(),
        headers,
        body,
        truncated,
        size_bytes,
        doc,
    })
}

/// A pre-request script's changes: onto the request, the vars this send
/// resolves with (and the profile, `env_updates`) and the timeout.
fn apply_mutations_pre(
    state: &mut WorkingState,
    env_vars: &mut BTreeMap<String, String>,
    env_updates: &mut Vec<(String, String)>,
    conn: &mut conn::Conn,
    m: scripts::ScriptMutations,
) {
    if let Some(u) = m.set_url {
        state.url = u;
    }
    if let Some(meth) = m.set_method {
        state.method = meth;
    }
    if let Some(b) = m.set_body {
        state.body = b;
    }
    if let Some(ms) = m.set_timeout_ms {
        conn.timeout_ms = ms;
    }
    for k in &m.remove_headers {
        state.headers.retain(|h| !h.key.eq_ignore_ascii_case(k));
    }
    for (k, v) in m.set_headers {
        if let Some(p) = state
            .headers
            .iter_mut()
            .find(|p| p.key.eq_ignore_ascii_case(&k))
        {
            p.value = v;
            p.enabled = true;
        } else {
            state.headers.push(KvPair {
                key: k,
                value: v,
                enabled: true,
                secret: false,
            });
        }
    }
    for (k, v) in m.set_vars {
        env_vars.insert(k.clone(), v.clone());
        env_updates.push((k, v));
    }
}

/// `:name` segments of `url` filled from the `:name` params (enabled
/// ones), which leave the query; `(url, the query params)`.
fn resolve_path_params(url: &str, params: &[KvPair]) -> (String, Vec<KvPair>) {
    let (path_params, query): (Vec<KvPair>, Vec<KvPair>) =
        params.iter().cloned().partition(|p| p.key.starts_with(':'));
    if path_params.is_empty() {
        return (url.to_string(), query);
    }
    let (head, tail) = match url.find(['?', '#']) {
        Some(i) => url.split_at(i),
        None => (url, ""),
    };
    let segs: Vec<String> = head
        .split('/')
        .map(|seg| {
            match seg.strip_prefix(':').and_then(|name| {
                path_params
                    .iter()
                    .find(|p| p.enabled && &p.key[1..] == name)
            }) {
                Some(p) => p.value.clone(),
                None => seg.to_string(),
            }
        })
        .collect();
    (segs.join("/") + tail, query)
}

#[cfg(test)]
mod url_split_tests {
    use super::split_url_parts;

    /// `:name` segments only: a port or a `{{host}}:8080` is left alone,
    /// a disabled path param leaves its segment, the query keeps the rest.
    #[test]
    fn path_params_fill_their_segments() {
        let kv = |k: &str, v: &str, on: bool| super::KvPair {
            key: k.into(),
            value: v.into(),
            enabled: on,
            secret: false,
        };
        let params = vec![
            kv(":id", "42", true),
            kv(":org", "acme", true),
            kv(":off", "x", false),
            kv("page", "1", true),
        ];
        let (url, rest) = super::resolve_path_params(
            "http://{{host}}:8080/orgs/:org/users/:id/:off?x=:id#:id",
            &params,
        );
        assert_eq!(url, "http://{{host}}:8080/orgs/acme/users/42/:off?x=:id#:id");
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].key, "page");
        let (url, _) = super::resolve_path_params("https://x/:id", &[]);
        assert_eq!(url, "https://x/:id");
    }

    #[test]
    fn full_url_with_query_and_fragment() {
        let p = split_url_parts("https://api.example.com:8080/v1/users?id=42&q=x#section");
        assert_eq!(p.host, "api.example.com:8080");
        assert_eq!(p.path, "/v1/users");
        assert_eq!(p.query, "id=42&q=x");
    }

    #[test]
    fn no_scheme() {
        let p = split_url_parts("api.example.com/v1");
        assert_eq!(p.host, "api.example.com");
        assert_eq!(p.path, "/v1");
        assert_eq!(p.query, "");
    }

    #[test]
    fn host_only() {
        let p = split_url_parts("https://api.example.com");
        assert_eq!(p.host, "api.example.com");
        assert_eq!(p.path, "");
        assert_eq!(p.query, "");
    }

    #[test]
    fn query_without_path() {
        let p = split_url_parts("https://api.example.com?token=abc");
        assert_eq!(p.host, "api.example.com");
        assert_eq!(p.path, "");
        assert_eq!(p.query, "token=abc");
    }

    #[test]
    fn handles_trailing_whitespace() {
        let p = split_url_parts("  https://api.example.com/v1  ");
        assert_eq!(p.host, "api.example.com");
        assert_eq!(p.path, "/v1");
    }
}

#[cfg(test)]
mod var_hover_tests {
    use super::var_at_cursor;

    #[test]
    fn cursor_inside_braces_finds_name() {
        // text: "https://api/{{user_id}}/posts"
        //                    ^ cursor at byte 14 — inside `{{user_id}}`
        let s = "https://api/{{user_id}}/posts";
        assert_eq!(var_at_cursor(s, 14), Some("user_id".into()));
    }

    #[test]
    fn cursor_at_opening_brace_finds_name() {
        let s = "https://api/{{user_id}}/posts";
        let pos = s.find("{{").unwrap();
        assert_eq!(var_at_cursor(s, pos), Some("user_id".into()));
    }

    #[test]
    fn cursor_just_past_closing_brace_finds_name() {
        // Right after `}}` — still considered inside the token so the
        // hover stays visible while the user types after it.
        let s = "{{user_id}}/posts";
        assert_eq!(var_at_cursor(s, "{{user_id}}".len()), Some("user_id".into()));
    }

    #[test]
    fn cursor_outside_returns_none() {
        let s = "{{a}} plus {{b}}";
        // Cursor between the two tokens, in the literal " plus " span.
        let pos = s.find(" plus ").unwrap() + 3;
        assert_eq!(var_at_cursor(s, pos), None);
    }

    #[test]
    fn second_var_in_string_resolves() {
        let s = "{{a}} plus {{b}}";
        let pos = s.rfind("{{").unwrap() + 2;
        assert_eq!(var_at_cursor(s, pos), Some("b".into()));
    }

    #[test]
    fn whitespace_in_braces_tolerated() {
        // `apply_vars` is strict but the hover is forgiving.
        let s = "{{ user_id }}";
        assert_eq!(var_at_cursor(s, 5), Some("user_id".into()));
    }

    #[test]
    fn unclosed_braces_are_ignored() {
        let s = "look {{here";
        assert_eq!(var_at_cursor(s, 7), None);
    }

    #[test]
    fn empty_var_is_none() {
        let s = "{{}}";
        assert_eq!(var_at_cursor(s, 2), None);
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use kludge_storage::{Section, StorageResult};
    use ratatui::{Terminal, backend::TestBackend};

    struct FakeKv;

    impl KvStore for FakeKv {
        fn get(&self, _: &str, _: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(None)
        }
        fn put(&self, _: &str, _: &[u8], _: &[u8]) -> StorageResult<()> {
            Ok(())
        }
        fn delete(&self, _: &str, _: &[u8]) -> StorageResult<()> {
            Ok(())
        }
        fn iter(&self, _: &str, _: usize, _: usize) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(Vec::new())
        }
        fn iter_keys(&self, _: &str, _: usize, _: usize) -> StorageResult<Vec<Vec<u8>>> {
            Ok(Vec::new())
        }
        fn len(&self, _: &str) -> StorageResult<usize> {
            Ok(0)
        }
        fn clear(&self, _: &str) -> StorageResult<()> {
            Ok(())
        }
        fn tables(&self) -> StorageResult<Vec<String>> {
            Ok(Vec::new())
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
    }

    fn tab_with_queued_oauth(rt: &tokio::runtime::Runtime) -> HttpTab {
        let mut t = HttpTab::new(
            Arc::new(FakeKv),
            rt.handle().clone(),
            &SessionCtx::default(),
        );
        let (tx, rx) = mpsc::channel();
        tx.send((String::new(), OAuthMsg::Error("denied".into())))
            .unwrap();
        t.oauth_rx = Some(rx);
        t
    }

    fn status(t: &HttpTab) -> Option<&str> {
        t.status.as_ref().map(|(m, _)| m.as_str())
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    #[test]
    fn poll_merges_a_queued_result_without_a_render() {
        let rt = rt();
        let mut t = tab_with_queued_oauth(&rt);
        assert!(t.poll(), "a merged result asks for a redraw");
        assert_eq!(status(&t), Some("oauth failed: denied"));
        assert!(t.oauth_rx.is_none());
        assert!(!t.poll(), "nothing queued -> nothing to draw");
    }

    use crate::test_support::MemKv;

    fn settle_envs(t: &mut HttpTab) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while t.env_loading() && Instant::now() < deadline {
            t.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn screen(t: &mut HttpTab, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        let b = term.backend().buffer();
        (0..b.area.height)
            .map(|y| {
                (0..b.area.width)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    fn key(t: &mut HttpTab, c: KeyCode) {
        t.handle_event(&Event::Key(crossterm::event::KeyEvent::new(
            c,
            crossterm::event::KeyModifiers::NONE,
        )))
    }

    fn keys(t: &mut HttpTab, s: &str) {
        for c in s.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\t' => KeyCode::Tab,
                '\x1b' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            key(t, code);
        }
    }

    #[derive(Clone, Default)]
    struct MemClip(Arc<std::sync::Mutex<String>>);
    impl Clip for MemClip {
        fn get(&mut self) -> Result<String, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn set(&mut self, t: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = t.to_string();
            Ok(())
        }
    }

    const SECRET: &str = "http-s3cret";

    /// Seeded store: `dev` has an http HOST, an http secret and an env
    /// RUST_LOG; `shared` has PORT. The tab is on `dev`, loaded.
    fn dev_tab(rt: &tokio::runtime::Runtime) -> (HttpTab, EnvStore, MemClip) {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let store = EnvStore::new(kv.clone());
        store.seed_defaults().unwrap();
        let mut dev = store.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "HOST", "dev.example");
        dev.set(Section::Http, "API_TOKEN", SECRET);
        dev.set(Section::Env, "RUST_LOG", "debug");
        store.save(&dev).unwrap();
        let mut shared = EnvProfile::new(SHARED_PROFILE);
        shared.set(Section::Http, "PORT", "8443");
        store.save(&shared).unwrap();
        let mut t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
        let clip = MemClip::default();
        t.set_clip(Box::new(clip.clone()));
        assert!(
            !t.env_loading(),
            "nothing loads before the shell names a profile"
        );
        t.profile_changed("dev");
        settle_envs(&mut t);
        (t, store, clip)
    }

    /// `{{KEY}}`: the active profile's `http` part over its `env` part,
    /// over `shared` (same order), over collection vars.
    #[test]
    fn keys_resolve_http_then_env_then_shared() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let store = EnvStore::new(kv.clone());
        store.seed_defaults().unwrap();
        let mut dev = store.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "A", "dev-http");
        dev.set(Section::Env, "A", "dev-env");
        dev.set(Section::Env, "B", "dev-env");
        store.save(&dev).unwrap();
        let mut shared = EnvProfile::new(SHARED_PROFILE);
        for (s, k, v) in [
            (Section::Http, "A", "sh-http"),
            (Section::Http, "B", "sh-http"),
            (Section::Http, "C", "sh-http"),
            (Section::Env, "C", "sh-env"),
            (Section::Env, "D", "sh-env"),
        ] {
            shared.set(s, k, v);
        }
        store.save(&shared).unwrap();
        let mut t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
        t.profile_changed("dev");
        settle_envs(&mut t);
        assert_eq!(
            t.resolve_vars("{{A}} {{B}} {{C}} {{D}}"),
            "dev-http dev-env sh-http sh-env"
        );
    }

    /// A placeholder (a key created in another profile, copied here
    /// empty) gives `{{KEY}}` nothing: `shared`'s value and a collection
    /// var still answer, and a key nobody sets stays `{{KEY}}`. Once
    /// filled - with an empty value too - it is the active profile's.
    #[test]
    fn a_placeholder_overrides_neither_shared_nor_a_collection_var() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let store = EnvStore::new(kv.clone());
        store.seed_defaults().unwrap();
        let mut shared = EnvProfile::new(SHARED_PROFILE);
        shared.set(Section::Http, "HOST", "shared.example");
        store.save(&shared).unwrap();
        let mut qa = store.load("qa").unwrap().unwrap();
        qa.set(Section::Http, "HOST", "qa.example");
        qa.set(Section::Http, "TENANT", "t-qa");
        qa.set(Section::Env, "LEVEL", "debug");
        store.save_edit(&qa).unwrap();
        let dev = store.load("dev").unwrap().unwrap();
        for k in ["HOST", "TENANT"] {
            assert!(dev.get(Section::Http, k).unwrap().placeholder, "{k}");
        }
        assert!(dev.get(Section::Env, "LEVEL").unwrap().placeholder);
        let mut t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
        t.collections.push(Collection {
            name: "api".into(),
            vars: vec![crate::import::kv("TENANT", "t-coll", true)],
            ..Collection::default()
        });
        t.profile_changed("dev");
        settle_envs(&mut t);
        let col = Some(t.collections.len() - 1);
        let map = t.vars_map_for(col, "");
        assert_eq!(map.get("HOST").map(String::as_str), Some("shared.example"));
        assert_eq!(map.get("TENANT").map(String::as_str), Some("t-coll"));
        assert!(!map.contains_key("LEVEL"), "no value, not \"\"");
        assert_eq!(
            apply_vars("{{HOST}} {{LEVEL}}", &map),
            "shared.example {{LEVEL}}"
        );
        // Filled, even with empty: the profile's value wins again.
        let mut dev = store.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "TENANT", "");
        store.save_edit(&dev).unwrap();
        t.poll();
        settle_envs(&mut t);
        let map = t.vars_map_for(col, "");
        assert_eq!(map.get("TENANT").map(String::as_str), Some(""));
        assert_eq!(map.get("HOST").map(String::as_str), Some("shared.example"));
    }

    /// The Profiles view masks a secret, the `{{var}}` hover says
    /// `********`, and a send still resolves the real value; a script's
    /// env update and a cookie write go back to the store.
    #[test]
    fn profile_vars_come_from_the_store_and_secrets_stay_masked() {
        let rt = rt();
        let (mut t, store, _) = dev_tab(&rt);
        assert_eq!(t.active_env_name(), "dev");
        assert_eq!(
            t.resolve_vars("https://{{HOST}}:{{PORT}}/?k={{API_TOKEN}}&l={{RUST_LOG}}"),
            format!("https://dev.example:8443/?k={SECRET}&l=debug")
        );

        keys(&mut t, "E");
        let text = screen(&mut t, 160, 40);
        assert!(text.contains("API_TOKEN") && text.contains(MASK), "{text}");
        assert!(text.contains("[http]") && text.contains("[env]"), "{text}");
        assert!(!text.contains(SECRET), "{text}");

        t.url = "https://x/?k={{API_TOKEN}}".into();
        t.edit_target = Some(EditTarget::Url);
        t.edit_cursor = t.url.len() - 4;
        assert_eq!(
            t.current_var_hover(),
            Some(("API_TOKEN".into(), Some(MASK.to_string())))
        );
        t.edit_target = None;

        // A script's `mut:env` update is saved to the profile (a new key
        // lands in `http`; an env-only key is updated where it is).
        t.apply_env_updates(vec![
            ("SESSION_TOKEN".into(), "abc".into()),
            ("RUST_LOG".into(), "trace".into()),
        ]);
        let dev = store.load("dev").unwrap().unwrap();
        let st = dev.get(Section::Http, "SESSION_TOKEN").unwrap();
        assert_eq!(st.value, "abc");
        assert!(st.secret, "flagged by name");
        assert_eq!(dev.get(Section::Env, "RUST_LOG").unwrap().value, "trace");
        assert!(dev.get(Section::Http, "RUST_LOG").is_none());
        // A Set-Cookie lands in the profile's jar without a history entry.
        let versions = store.history("dev").unwrap().len();
        t.apply_set_cookies(
            "https://dev.example/",
            &[("set-cookie".into(), "sid=1; Path=/".into())],
        );
        assert_eq!(store.load("dev").unwrap().unwrap().cookies.len(), 1);
        assert_eq!(store.history("dev").unwrap().len(), versions);
    }

    /// A terminal paste on the Profiles grid: ignored from the list,
    /// merged like `p` once the grid has focus (http and env alike), and
    /// into the value while an edit form is open.
    #[test]
    fn a_terminal_paste_on_the_profiles_grid_merges_or_fills_the_value() {
        let rt = rt();
        let (mut t, _store, clip) = dev_tab(&rt);
        t.focused = Pane::Sidebar;
        keys(&mut t, "L");
        let block = "PASTED_HTTP=1\nOTHER=2\n";
        t.handle_event(&Event::Paste(block.into()));
        let g = t.prof_grid.as_ref().unwrap();
        assert!(!g.dirty(), "the list has focus: nothing lands");
        keys(&mut t, "l");
        t.handle_event(&Event::Paste(block.into()));
        let g = t.prof_grid.as_ref().unwrap();
        assert_eq!(g.work.get(Section::Http, "PASTED_HTTP").unwrap().value, "1");
        let st = t
            .status
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        assert!(st.contains("added 2"), "{st}");
        keys(&mut t, "G");
        t.handle_event(&Event::Paste("PASTED_ENV=x\n".into()));
        let g = t.prof_grid.as_ref().unwrap();
        assert_eq!(g.work.get(Section::Env, "PASTED_ENV").unwrap().value, "x");
        // Editing a value: the paste's first line goes into it.
        keys(&mut t, "a");
        t.handle_event(&Event::Paste("TYPED_KEY\nignored".into()));
        keys(&mut t, "\tval\n");
        let g = t.prof_grid.as_ref().unwrap();
        assert_eq!(g.work.get(Section::Env, "TYPED_KEY").unwrap().value, "val");
        assert!(
            clip.0.lock().unwrap().is_empty(),
            "the clipboard is not used"
        );
    }

    /// The sidebar: `H`/`L` switch Collections | Profiles, `Enter` posts
    /// `SetProfile` (the profile moves only when the shell calls back),
    /// `l` enters the grid, `a` adds through the compact form, `w`
    /// saves; the request pane has no Vars sub-tab.
    #[test]
    fn the_sidebar_profiles_view_sets_edits_and_saves() {
        let rt = rt();
        let (mut t, store, clip) = dev_tab(&rt);
        t.focused = Pane::Sidebar;
        keys(&mut t, "L");
        assert_eq!(t.side_view, SideView::Profiles);
        assert_eq!(t.prof_cursor, 1, "starts on this session's profile (dev)");
        let s = screen(&mut t, 160, 40);
        assert!(s.contains("Profiles (http: follows app)"), "{s}");
        assert!(s.contains(" @ dev"), "{s}");
        assert!(!s.contains("*@ dev"), "* only marks an HTTP-only pin: {s}");
        keys(&mut t, "j\n");
        match t.take_pending_action() {
            Some(TabAction::SetProfile(n)) => assert_eq!(n, "qa"),
            _ => panic!("Enter posts SetProfile"),
        }
        assert_eq!(t.active_env_name(), "dev", "the shell decides");
        t.profile_changed("qa");
        assert!(screen(&mut t, 160, 40).contains(" @ qa"));

        keys(&mut t, "k");
        assert_eq!(t.prof_grid.as_ref().unwrap().name, "dev");
        keys(&mut t, "l");
        assert_eq!(t.prof_focus, ProfFocus::Grid);
        // On the [env] header: `a` adds to env.
        keys(&mut t, "G");
        keys(&mut t, "a");
        assert!(t.captures_input(), "the form owns the keys");
        let s = screen(&mut t, 160, 40);
        assert!(s.contains("add var under [env]"), "{s}");
        keys(&mut t, "PORT\t8080\n");
        assert!(!t.captures_input());
        assert!(t.prof_grid.as_ref().unwrap().dirty());
        // Moving the list with unsaved edits is refused.
        keys(&mut t, "hj");
        assert_eq!(t.prof_cursor, 1);
        assert!(status(&t).unwrap().contains("unsaved"));
        keys(&mut t, "w");
        let dev = store.load("dev").unwrap().unwrap();
        assert_eq!(dev.get(Section::Env, "PORT").unwrap().value, "8080");
        assert_eq!(
            t.resolve_vars("{{PORT}}"),
            "8443",
            "http (shared) wins over env"
        );
        // `y` in the grid copies the real value.
        keys(&mut t, "lgjjy");
        assert_eq!(*clip.0.lock().unwrap(), SECRET);
        keys(&mut t, "\x1b");
        assert_eq!(t.prof_focus, ProfFocus::List);

        // Collection vars live in the sidebar; the Vars sub-tab holds the
        // request's own (`vars:pre-request` / `vars:post-response`).
        assert!(t.vars_pre.is_empty() && t.vars_post.is_empty());
    }

    /// Two selections per session: `Enter` sets the app profile (`@`;
    /// the HTTP one follows while linked), `s` pins the HTTP profile
    /// (`*`, the tab bar's note, `{{KEY}}`), `=` re-links.
    #[test]
    fn enter_sets_the_app_profile_s_pins_http_and_equals_relinks() {
        let rt = rt();
        let (mut t, _, _) = dev_tab(&rt);
        assert_eq!(t.profile_note(), None, "linked: nothing to add");
        // `s` on qa: HTTP only.
        keys(&mut t, "Ejs");
        assert_eq!(t.active_env_name(), "qa");
        assert_eq!(t.app_profile_name(), "dev");
        assert!(
            t.take_pending_action().is_none(),
            "s leaves the app profile"
        );
        assert_eq!(t.focused, Pane::Sidebar, "s pins, it does not send");
        assert_eq!(t.profile_note().as_deref(), Some("http:qa"));
        assert_eq!(t.resolve_vars("{{HOST}}"), "{{HOST}}", "qa has no HOST");
        let s = screen(&mut t, 160, 40);
        assert!(s.contains("Profiles (http: qa)"), "{s}");
        assert!(s.contains(" @ dev") && s.contains("*  qa"), "{s}");
        // The app moving (Settings `s`, another tab) leaves a pinned one.
        t.profile_changed("prod");
        assert_eq!(t.active_env_name(), "qa");
        // `=`: follow the app again.
        keys(&mut t, "=");
        assert_eq!(t.active_env_name(), "prod");
        assert_eq!(t.profile_note(), None);
        assert!(screen(&mut t, 160, 40).contains("Profiles (http: follows app)"));
        // `Enter` on dev: the shell calls back; linked, both move.
        keys(&mut t, "k");
        assert_eq!(t.prof_cursor, 1);
        keys(&mut t, "\n");
        match t.take_pending_action() {
            Some(TabAction::SetProfile(n)) => assert_eq!(n, "dev"),
            _ => panic!("Enter posts SetProfile"),
        }
        t.profile_changed("dev");
        assert_eq!((t.app_profile_name(), t.active_env_name()), ("dev", "dev"));
        assert_eq!(t.resolve_vars("{{HOST}}"), "dev.example");
        // `Enter` while pinned: the app moves, the pin stays.
        keys(&mut t, "js");
        keys(&mut t, "k\n");
        assert!(matches!(
            t.take_pending_action(),
            Some(TabAction::SetProfile(n)) if n == "dev"
        ));
        assert!(status(&t).unwrap().contains("pinned"), "{:?}", status(&t));
    }

    /// The Profiles view's permanent footer, `n` (new), `l` (edit), `Esc`
    /// (back to Collections) and `]` / `[` (leave, like any area).
    #[test]
    fn the_profiles_footer_and_its_keys() {
        use crate::test_support::press;
        use crossterm::event::KeyCode;
        let rt = rt();
        let (mut t, _, _) = dev_tab(&rt);
        keys(&mut t, "E");
        let s = screen(&mut t, 320, 40);
        assert!(
            s.contains("Enter app profile  s http only  = follow app  n new  l edit  [ ] leave"),
            "one line when it fits: {s}"
        );
        // Narrow: wrapped at its gaps, every key still shown.
        let s = screen(&mut t, 120, 40);
        for part in [
            "Enter app profile",
            "s http only",
            "= follow app",
            "[ ] leave",
        ] {
            assert!(s.contains(part), "{part}: {s}");
        }
        assert_eq!(
            crate::profiles::footer_lines(crate::profiles::PROFILES_FOOTER, 30),
            vec![
                "Enter app profile  s http only",
                "= follow app  n new  l edit",
                "[ ] leave"
            ]
        );
        // `l`: the grid; `Esc` there: the list; `Esc` again: Collections.
        keys(&mut t, "l");
        assert_eq!(t.prof_focus, ProfFocus::Grid);
        keys(&mut t, "\x1b");
        assert_eq!(t.prof_focus, ProfFocus::List);
        keys(&mut t, "\x1b");
        assert_eq!(t.side_view, SideView::Collections);
        assert_eq!(t.focused, Pane::Sidebar);
        // `n`: the new-profile form.
        keys(&mut t, "E");
        keys(&mut t, "n");
        assert!(t.captures_input(), "n opens the grid's name form");
        keys(&mut t, "\x1b");
        assert!(!t.captures_input());
        // `]` / `[` leave the view from the list and from the grid.
        keys(&mut t, "]");
        assert_eq!(t.focused, Pane::Request);
        keys(&mut t, "El");
        assert_eq!(t.prof_focus, ProfFocus::Grid);
        keys(&mut t, "[");
        assert_eq!(t.focused, Pane::Response, "[ from the grid leaves too");
        // Arrows stay inside the sidebar.
        keys(&mut t, "E");
        press(&mut t, KeyCode::Right);
        press(&mut t, KeyCode::Right);
        assert_eq!(t.focused, Pane::Sidebar);
        press(&mut t, KeyCode::Left);
        press(&mut t, KeyCode::Left);
        assert_eq!(t.focused, Pane::Sidebar);
    }

    /// `E` from any pane jumps to the sidebar's Profiles view.
    #[test]
    fn e_from_anywhere_focuses_the_profiles_view() {
        let rt = rt();
        let (mut t, _, _) = dev_tab(&rt);
        t.focused = Pane::Response;
        keys(&mut t, "E");
        assert_eq!(t.focused, Pane::Sidebar);
        assert_eq!(t.side_view, SideView::Profiles);
        assert_eq!(t.prof_focus, ProfFocus::List);
        assert!(!t.captures_input(), "no picker popup any more");
        // H goes back to Collections.
        keys(&mut t, "H");
        assert_eq!(t.side_view, SideView::Collections);
    }

    /// The raw `.env` mode shows both parts under markers, masks
    /// secrets, and `:wq` saves.
    #[test]
    fn raw_mode_round_trips_both_parts() {
        let rt = rt();
        let (mut t, store, _) = dev_tab(&rt);
        keys(&mut t, "El");
        keys(&mut t, "R");
        assert!(t.captures_input());
        let s = screen(&mut t, 160, 40);
        assert!(s.contains("# [http]") && s.contains("# [env]"), "{s}");
        assert!(
            s.contains("API_TOKEN=********") && !s.contains(SECRET),
            "{s}"
        );
        keys(&mut t, "GoNEW=1\x1b:wq\n");
        assert!(!t.captures_input());
        let dev = store.load("dev").unwrap().unwrap();
        assert_eq!(dev.get(Section::Env, "NEW").unwrap().value, "1");
        assert_eq!(dev.get(Section::Http, "API_TOKEN").unwrap().value, SECRET);
    }

    /// A 12-row sample of the sidebar's Profiles view (print it with
    /// `HTTP_DUMP=1`), ASCII / box drawing only, secret-free.
    #[test]
    fn the_profiles_sidebar_sample() {
        let rt = rt();
        let (mut t, _, _) = dev_tab(&rt);
        keys(&mut t, "El");
        let s = screen(&mut t, 144, 12);
        let side: Vec<String> = s.lines().map(|l| l.chars().take(36).collect()).collect();
        let side = side.join("\n");
        if std::env::var_os("HTTP_DUMP").is_some() {
            println!("{side}");
        }
        assert!(
            side.chars()
                .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)),
            "{side}"
        );
        assert!(!side.contains(SECRET));
        assert!(
            side.contains("Profiles") && side.contains("[http]"),
            "{side}"
        );
    }

    /// A script sees the session's child env (the active profile's `env`
    /// part) - when `python3` is on PATH.
    #[test]
    fn scripts_get_the_session_child_env() {
        let has_python = std::process::Command::new("python3")
            .arg("-c")
            .arg("pass")
            .output()
            .is_ok_and(|o| o.status.success());
        if !has_python {
            eprintln!("skipped: no python3");
            return;
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let seg = scripts::Segment::new(
            "request pre-request",
            ScriptLang::Python,
            "import os; print(os.environ.get('KLUDGE_T_VAR', '-'), os.environ.get('HOME', '-'))",
        )
        .unwrap();
        let env = vec![
            ("KLUDGE_T_VAR".to_string(), "from-profile".to_string()),
            ("HOME".to_string(), String::new()),
        ];
        let out = rt.block_on(scripts::run_group(
            ScriptLang::Python,
            &[&seg],
            &serde_json::json!({}),
            &env,
        ));
        assert_eq!(
            out.stdout.trim(),
            "from-profile -",
            "{out:?}",
            out = out.stderr
        );
    }

    #[test]
    fn render_does_not_consume_a_queued_result() {
        let rt = rt();
        let mut t = tab_with_queued_oauth(&rt);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        assert!(t.oauth_rx.is_some(), "render left the result queued");
        assert_eq!(status(&t), None);
        assert!(t.poll());
        assert_eq!(status(&t), Some("oauth failed: denied"));
    }
}

/// Plan test 4: pane navigation.
#[cfg(test)]
mod nav_tests {
    use std::sync::Arc;

    use crossterm::event::KeyCode;
    use kludge_storage::KvStore;
    use kludge_tab_api::Tab;

    use super::*;
    use crate::test_support::{MemKv, keys, press, tab_with_requests};

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    fn tab(rt: &tokio::runtime::Runtime) -> HttpTab {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        tab_with_requests(rt, kv, 2)
    }

    /// Only `]` / `[` move between the areas; arrows and `h j k l`
    /// stay inside the focused one.
    #[test]
    fn only_brackets_walk_sidebar_request_response() {
        let rt = rt();
        let mut t = tab(&rt);
        assert_eq!(t.focused, Pane::Sidebar);
        for code in [KeyCode::Right, KeyCode::Right, KeyCode::Left, KeyCode::Left] {
            press(&mut t, code);
            assert_eq!(
                t.focused,
                Pane::Sidebar,
                "{code:?} never leaves the sidebar"
            );
        }
        keys(&mut t, "hl");
        assert_eq!(t.focused, Pane::Sidebar, "nor do h / l");

        // `]` / `[`: the areas, wrapping.
        keys(&mut t, "]");
        assert_eq!(t.focused, Pane::Request, "] does");
        keys(&mut t, "]");
        assert_eq!(t.focused, Pane::Response);
        keys(&mut t, "]");
        assert_eq!(t.focused, Pane::Sidebar);
        keys(&mut t, "[");
        assert_eq!(t.focused, Pane::Response);
        keys(&mut t, "[[");
        assert_eq!(t.focused, Pane::Sidebar);

        // The response: arrows scroll sideways, never leave.
        keys(&mut t, "[");
        for code in [KeyCode::Left, KeyCode::Right, KeyCode::Right] {
            press(&mut t, code);
        }
        keys(&mut t, "hl");
        assert_eq!(t.focused, Pane::Response);

        // The request pane: Left / Right / h / l are sub-tabs.
        keys(&mut t, "[");
        assert_eq!(t.focused, Pane::Request);
        t.request_tab = REQUEST_TABS.iter().position(|n| *n == "Body").unwrap();
        press(&mut t, KeyCode::Left);
        assert_eq!(
            REQUEST_TABS[t.request_tab], "Headers",
            "Left: the previous sub-tab"
        );
        assert_eq!(t.focused, Pane::Request);
        t.request_tab = REQUEST_TABS.iter().position(|n| *n == "Body").unwrap();
        press(&mut t, KeyCode::Right);
        assert_eq!(REQUEST_TABS[t.request_tab], "Auth", "Right: the next one");
        keys(&mut t, "h");
        assert_eq!(REQUEST_TABS[t.request_tab], "Body");
        keys(&mut t, "l");
        assert_eq!(REQUEST_TABS[t.request_tab], "Auth");
        assert_eq!(t.focused, Pane::Request);

        // The URL bar is the top of the request area; its ends are edges.
        t.request_tab = 0;
        keys(&mut t, "k");
        assert_eq!(t.focused, Pane::Url, "k at the top of Params goes up");
        keys(&mut t, "j");
        assert_eq!(t.focused, Pane::Request);
        press(&mut t, KeyCode::Up);
        assert!(t.focused == Pane::Url && t.url_field == UrlField::Method);
        press(&mut t, KeyCode::Left);
        assert!(
            t.focused == Pane::Url && t.url_field == UrlField::Method,
            "the left end"
        );
        keys(&mut t, "ll");
        assert!(
            t.focused == Pane::Url && t.url_field == UrlField::Url,
            "the right end"
        );
        press(&mut t, KeyCode::Right);
        assert_eq!(t.focused, Pane::Url);
    }

    /// In a key / value table `Left` / `Right` move between the key and
    /// value columns (then the sub-tab); `e` edits the column's cell.
    #[test]
    fn left_right_in_a_kv_table_pick_the_column() {
        let rt = rt();
        let mut t = tab(&rt);
        t.headers.push(KvPair::new());
        t.headers[0].key = "Accept".into();
        keys(&mut t, "]");
        t.request_tab = REQUEST_TABS.iter().position(|n| *n == "Headers").unwrap();
        assert_eq!(t.kv_col, KvColumn::Key);
        press(&mut t, KeyCode::Right);
        assert_eq!(t.kv_col, KvColumn::Value);
        assert_eq!(REQUEST_TABS[t.request_tab], "Headers");
        keys(&mut t, "e");
        assert_eq!(
            t.edit_target,
            Some(EditTarget::KvCell {
                which: KvWhich::Headers,
                row: 0,
                column: KvColumn::Value
            }),
            "e edits the value column"
        );
        press(&mut t, KeyCode::Esc);
        press(&mut t, KeyCode::Left);
        assert_eq!(t.kv_col, KvColumn::Key);
        press(&mut t, KeyCode::Left);
        assert_eq!(
            REQUEST_TABS[t.request_tab], "Params",
            "past the key: the sub-tab"
        );
        assert_eq!(t.focused, Pane::Request);
    }

    /// The tree: `l` / `Right` open or fold, `h` / `Left` fold or go to
    /// the parent.
    #[test]
    fn h_folds_or_goes_to_the_parent_in_the_tree() {
        let rt = rt();
        let mut t = tab(&rt);
        keys(&mut t, "jj");
        assert!(matches!(
            t.cursor_row(),
            Some(SidebarRow::Request { req: 1, .. })
        ));
        press(&mut t, KeyCode::Left);
        assert_eq!(t.sidebar_cursor, 0, "a request's parent: the collection");
        assert_eq!(t.tree_rows().len(), 3, "still open");
        keys(&mut t, "h");
        assert_eq!(t.tree_rows().len(), 1, "h on the open collection folds it");
        press(&mut t, KeyCode::Right);
        assert_eq!(t.tree_rows().len(), 3, "Right opens it again");
        assert_eq!(t.focused, Pane::Sidebar);
    }

    #[test]
    fn tab_switches_sub_tabs_and_the_shell_lets_it() {
        let rt = rt();
        let mut t = tab(&rt);
        assert!(!t.claims_tab_key(), "the sidebar leaves Tab to the shell");
        keys(&mut t, "]");
        assert!(t.claims_tab_key());
        assert_eq!(REQUEST_TABS[t.request_tab], "Params");
        press(&mut t, KeyCode::Tab);
        assert_eq!(REQUEST_TABS[t.request_tab], "Headers");
        press(&mut t, KeyCode::Tab);
        assert_eq!(REQUEST_TABS[t.request_tab], "Body");
        press(&mut t, KeyCode::BackTab);
        assert_eq!(REQUEST_TABS[t.request_tab], "Headers");
        keys(&mut t, "]");
        press(&mut t, KeyCode::Tab);
        assert_eq!(RESPONSE_TABS[t.response_tab], "Headers");
    }

    #[test]
    fn an_edited_field_swallows_arrows_and_h_l() {
        let rt = rt();
        let mut t = tab(&rt);
        // The URL in the one-line editor: arrows move its cursor.
        keys(&mut t, "]kle");
        assert!(t.edit_target == Some(EditTarget::Url));
        keys(&mut t, "abc");
        press(&mut t, KeyCode::Left);
        press(&mut t, KeyCode::Left);
        keys(&mut t, "hl");
        assert_eq!(t.focused, Pane::Url);
        assert_eq!(t.url, "ahlbc");
        assert!(t.captures_input());
        press(&mut t, KeyCode::Esc);

        // A header cell.
        keys(&mut t, "jLa");
        assert!(matches!(t.edit_target, Some(EditTarget::KvCell { .. })));
        press(&mut t, KeyCode::Right);
        press(&mut t, KeyCode::Left);
        keys(&mut t, "hl");
        assert_eq!(
            (t.focused, t.headers[0].key.as_str()),
            (Pane::Request, "hl")
        );
        press(&mut t, KeyCode::Esc);

        // The body in the vim buffer.
        keys(&mut t, "L");
        t.body_kind = BodyKind::Json;
        keys(&mut t, "e");
        assert!(t.body_edit.is_some() && t.captures_input());
        press(&mut t, KeyCode::Left);
        press(&mut t, KeyCode::Right);
        keys(&mut t, "hl][");
        assert!(t.body_edit.is_some(), "the buffer keeps its keys");
        assert_eq!(t.focused, Pane::Request);
    }

    #[test]
    fn in_the_tree_l_opens_and_right_stays() {
        let rt = rt();
        let mut t = tab(&rt);
        keys(&mut t, "jl");
        assert_eq!(
            t.focused,
            Pane::Sidebar,
            "l on a request keeps its tree meaning"
        );
        assert!(matches!(
            t.current,
            Some(SidebarRef::Request { req: 0, .. })
        ));
        keys(&mut t, "gg");
        keys(&mut t, "l");
        assert_eq!(t.tree_rows().len(), 1, "l on the collection folds it");
        press(&mut t, KeyCode::Right);
        assert_eq!(
            t.focused,
            Pane::Sidebar,
            "Right is l: never the request pane"
        );
        assert_eq!(t.tree_rows().len(), 3);
    }

    /// The keys that moved off a bare Space (the leader in every tab now):
    /// `m` / `Enter` the method, `m` a key / value row's `[x]` (Headers,
    /// Params, a Form body, a Multipart part), `t` / `Enter` Follow
    /// redirects, `Enter` the API key placement and the OAuth grant /
    /// PKCE. A Space reaching the tab does none of them.
    #[test]
    fn space_moved_to_t_m_and_enter() {
        let rt = rt();
        let mut t = tab(&rt);
        t.open_request_tab(0, 0);
        t.focused = Pane::Url;
        t.url_field = UrlField::Method;
        let m0 = t.method_idx;
        keys(&mut t, " ");
        assert_eq!(t.method_idx, m0, "Space: no method change");
        keys(&mut t, "m");
        assert_eq!(t.method_idx, (m0 + 1) % METHODS.len());
        keys(&mut t, "\n");
        assert_eq!(t.method_idx, (m0 + 2) % METHODS.len(), "Enter on the method");
        assert!(t.edit_target.is_none(), "Enter on the method edits nothing");

        // Headers: `m` toggles the row's [x].
        t.focused = Pane::Request;
        t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Headers").unwrap();
        t.headers = vec![crate::import::kv("X-A", "1", true)];
        t.headers_cursor = 0;
        keys(&mut t, " ");
        assert!(t.headers[0].enabled, "Space toggles nothing");
        keys(&mut t, "m");
        assert!(!t.headers[0].enabled);
        // A Form body: `m` is the row, `t` stays the body kind.
        t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Body").unwrap();
        t.body_kind = BodyKind::Form;
        t.body_form = vec![crate::import::kv("a", "1", true)];
        t.form_cursor = 0;
        keys(&mut t, "m");
        assert!(!t.body_form[0].enabled);
        keys(&mut t, "t");
        assert_eq!(t.body_kind, BodyKind::Form.next());
        // Multipart: `m`.
        t.body_kind = BodyKind::Multipart;
        t.body_multipart = vec![MultipartRow::new()];
        t.multipart_cursor = 0;
        let on = t.body_multipart[0].enabled;
        keys(&mut t, " ");
        assert_eq!(t.body_multipart[0].enabled, on);
        keys(&mut t, "m");
        assert_eq!(t.body_multipart[0].enabled, !on);

        // Settings: `t` / `Enter` on Follow redirects.
        t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Settings").unwrap();
        t.settings_cursor = 1;
        let follow = t.follow_redirects;
        keys(&mut t, " ");
        assert_eq!(t.follow_redirects, follow);
        keys(&mut t, "t");
        assert_eq!(t.follow_redirects, !follow);
        keys(&mut t, "\n");
        assert_eq!(t.follow_redirects, follow);

        // Auth: `Enter` on the API key placement (`t` is the auth kind).
        t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Auth").unwrap();
        t.auth.kind = AuthKind::ApiKey;
        t.auth_cursor = 2;
        let placement = t.auth.api_key_in;
        keys(&mut t, " ");
        assert_eq!(t.auth.api_key_in, placement);
        keys(&mut t, "\n");
        assert_eq!(t.auth.api_key_in, placement.toggled());
        assert!(t.edit_target.is_none());
        // OAuth: `Enter` on PKCE flips it.
        t.auth.kind = AuthKind::OAuth2;
        t.auth.oauth.grant = OAuthGrant::AuthorizationCode;
        let fields = oauth_visible_fields(t.auth.oauth.grant);
        t.auth_cursor = fields.iter().position(|f| *f == OAuthField::Pkce).unwrap();
        let pkce = t.auth.oauth.pkce;
        keys(&mut t, " ");
        assert_eq!(t.auth.oauth.pkce, pkce);
        keys(&mut t, "\n");
        assert_eq!(t.auth.oauth.pkce, !pkce);
    }
}

/// The chat context (what a chat turn carries from this tab) masks as
/// `kl http show` / `history show` mask.
#[cfg(test)]
mod chat_context_mask_tests {
    use kludge_tab_api::Tab;

    use crate::KvPair;
    use crate::test_support::{MemKv, net_rt, tab_with_requests};

    fn pair(k: &str, v: &str) -> KvPair {
        KvPair {
            key: k.into(),
            value: v.into(),
            enabled: true,
            secret: false,
        }
    }

    #[test]
    fn the_chat_context_masks_credentials_queries_and_bodies() {
        let rt = net_rt();
        let mut t = tab_with_requests(&rt, std::sync::Arc::new(MemKv::default()), 0);
        t.url =
            "https://me:pw-fake-1@api.example/x?api_key=ak-fake-2&X-Amz-Signature=sig-fake-3&page=2"
                .into();
        t.headers = vec![
            pair("Authorization", "Bearer tok-fake-4"),
            pair("X-Api-Key", "hk-fake-5"),
            pair("Accept", "application/json"),
        ];
        t.params = vec![pair("code", "code-fake-6"), pair("page", "2")];
        t.body = r#"{"user": "me", "password": "pw-fake-7"}"#.into();
        let ctx = t.chat_context().unwrap();
        let bodies: Vec<String> = ctx
            .attachments
            .iter()
            .map(|a| match a {
                kludge_tab_api::Attachment::Json { value, .. } => value.to_string(),
                kludge_tab_api::Attachment::Text { body, .. } => body.clone(),
                kludge_tab_api::Attachment::File { path, .. } => path.display().to_string(),
            })
            .collect();
        let text = format!("{} {}", ctx.summary, bodies.join(" "));
        for secret in [
            "pw-fake-1",
            "ak-fake-2",
            "sig-fake-3",
            "tok-fake-4",
            "hk-fake-5",
            "code-fake-6",
            "pw-fake-7",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        for kept in ["api.example", "page=2", "Bearer", "application/json"] {
            assert!(text.contains(kept), "{kept} missing: {text}");
        }
        // A response's `Set-Cookie` goes through the same header rule.
        assert_eq!(
            crate::headless::chat_masked_header("Set-Cookie", "sid=ck-fake-8; Path=/"),
            "********"
        );
    }
}
