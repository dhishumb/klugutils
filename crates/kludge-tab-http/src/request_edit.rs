//! A one-shot edit of a saved request (`kludge http send <path> --edit -`,
//! 7.3): one JSON object, read by the CLI from stdin, that changes the
//! request's method / URL / headers / body for one send. Nothing is saved;
//! the edit lands in the tab's live fields after [`HttpTab::load_request`]
//! (and after a `--provider` fill), before `live_job` resolves `{{KEY}}`,
//! so an edited value's placeholders resolve as usual and the history row
//! records what was sent.
//!
//! The shape (every field optional; an omitted one keeps the saved value):
//!
//! ```text
//! {"method": "POST", "url": "...", "headers": {"Name": "value" | null},
//!  "body": "..." | null, "body_kind": "json",
//!  "auth": {"preset": "<PREFIX>"} | {"bearer": "<token>"} | null}
//! ```
//!
//! - `auth` (7.7): this send's auth instead of the effective one (its own
//!   or inherited): a token preset's token, or a bearer token, as
//!   `Authorization: Bearer`; an `Authorization` header (saved or in this
//!   edit) is dropped for it. `null` / omitted = as saved. The history
//!   row records the preset, or `Bearer ********` - never the token
//!   ([`AuthOverride`]).
//!
//! - `headers`, in the order given (parsed in order: this crate's
//!   `serde_json` has no `preserve_order`): a name matching one of the
//!   request's own headers (any case) sets the first such row's value in
//!   place and enables it (later rows of that name are dropped); `null`
//!   removes every row of that name; a new name is appended. An inherited
//!   (collection / folder) header is replaced by naming it, never removed.
//! - `body`: the text body (raw / json / graphql's query); `null` = no
//!   body (kind `none`). A body for a request whose kind is `form` or
//!   `multipart` is refused (those bodies are rows). A body given to a
//!   request with no body kind is sent as `raw` (the tab's rule for a
//!   saved body without a kind).
//! - `body_kind`: the name the saved request's kind serializes to
//!   ([`BODY_KIND_NAMES`]).
//! - **Masked passthrough**, per field: a header value equal to
//!   [`MASK`] (`********`), or a header value / the URL / the body equal to
//!   what `kludge http show --json`'s `edit` gives for it (the masked
//!   form, [`edit_masked_header`] / [`edit_masked_url`] /
//!   [`edit_masked_body`]), keeps the value it would otherwise have (the
//!   saved one; the provider's body with `--provider`). A value that still
//!   holds `********` otherwise is refused: a masked value is never sent
//!   as text.
//!
//! [`RequestEdit::parse`] checks the shape; [`HttpTab::apply_edit`] the
//! rest (it needs the request). Every problem is one line naming the
//! field; the CLI prints it as `kludge: http send --edit: <problem>` and
//! exits 2 with nothing sent.

use std::fmt;

use kludge_storage::MASK;
use serde::Serialize;
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::{BodyKind, HttpTab, KvPair, METHODS};

/// The edit's fields, in the order the unknown-field line lists them.
pub const EDIT_FIELDS: &[&str] = &["method", "url", "headers", "body", "body_kind", "auth"];

/// The auth one send uses instead of the saved one (`send --edit`'s
/// `auth`, the tab's `w` picker): a token preset (by prefix), or a bearer
/// token. Never saved; the `Debug` never shows the token.
#[derive(Clone, PartialEq, Eq)]
pub enum AuthOverride {
    /// A token preset's prefix (as the profile names it).
    Preset(String),
    /// A bearer token.
    Bearer(String),
}

impl fmt::Debug for AuthOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Preset(p) => f.debug_tuple("Preset").field(p).finish(),
            Self::Bearer(_) => f.write_str("Bearer(<given>)"),
        }
    }
}

impl AuthOverride {
    /// `preset JWT` / `a bearer token` (a status or stderr line; never the
    /// token).
    pub fn label(&self) -> String {
        match self {
            Self::Preset(p) => format!("preset {p}"),
            Self::Bearer(_) => "a bearer token".into(),
        }
    }

    /// The auth the history row records for this send: the preset, or
    /// `Bearer ********`.
    pub(crate) fn recorded(&self) -> crate::Auth {
        match self {
            Self::Preset(p) => crate::Auth {
                preset: p.clone(),
                ..crate::Auth::default()
            },
            Self::Bearer(_) => crate::Auth {
                kind: crate::AuthKind::Bearer,
                bearer_token: MASK.into(),
                ..crate::Auth::default()
            },
        }
    }
}

/// Every body kind, in the order the error line lists their names.
const BODY_KINDS: &[BodyKind] = &[
    BodyKind::None,
    BodyKind::Raw,
    BodyKind::Json,
    BodyKind::Form,
    BodyKind::Multipart,
    BodyKind::GraphQL,
];

/// The names `body_kind` takes: what a saved request's kind serializes to
/// (`none`, `raw`, `json`, `form`, `multipart`, `graph_q_l`).
pub fn body_kind_names() -> Vec<String> {
    BODY_KINDS.iter().map(|k| body_kind_name(*k)).collect()
}

/// [`body_kind_names`] for the docs (kept equal by a test).
pub const BODY_KIND_NAMES: &[&str] = &["none", "raw", "json", "form", "multipart", "graph_q_l"];

/// Kind `k` as the saved request serializes it.
pub fn body_kind_name(k: BodyKind) -> String {
    match serde_json::to_value(k) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// The methods `method` takes (the tab's, without `WS`: a WebSocket is
/// not sent from the command line).
pub fn edit_methods() -> Vec<&'static str> {
    METHODS.iter().copied().filter(|m| *m != "WS").collect()
}

/// Stdin held nothing but whitespace.
pub const EDIT_EMPTY: &str =
    "stdin is empty - pipe one JSON object ({} sends the request as saved)";

/// The problem lines (each the part after `kludge: http send --edit: `).
pub mod problem {
    use super::{EDIT_FIELDS, body_kind_names, edit_methods};

    /// Not JSON; `why` is serde_json's syntax error (it never quotes the
    /// input).
    pub fn not_json(why: &str) -> String {
        format!("not JSON ({why})")
    }
    /// JSON, but not an object.
    pub fn not_an_object(got: &str) -> String {
        format!("not a JSON object (got {got})")
    }
    /// A field the edit does not have.
    pub fn unknown_field(name: &str) -> String {
        format!(
            "unknown field `{name}` (the fields are {})",
            EDIT_FIELDS.join(", ")
        )
    }
    /// A field given twice.
    pub fn twice(name: &str) -> String {
        format!("field `{name}` given twice")
    }
    /// `field` holds the wrong JSON type.
    pub fn wrong_type(field: &str, want: &str, got: &str) -> String {
        format!("{field}: {want} (got {got})")
    }
    /// A method the tab does not send.
    pub fn bad_method(m: &str) -> String {
        format!("method `{m}`: one of {}", edit_methods().join(", "))
    }
    /// The URL is empty.
    pub const EMPTY_URL: &str = "url: empty";
    /// `field` (or header `name`) holds a line break.
    pub fn line_break(field: &str) -> String {
        format!("{field}: holds a line break")
    }
    /// A header name a request cannot carry.
    pub fn bad_header_name(name: &str) -> String {
        format!("headers: `{name}` is not a header name")
    }
    /// A header named twice (any case).
    pub fn header_twice(name: &str) -> String {
        format!("headers `{name}` given twice")
    }
    /// A body kind that is not one of the names.
    pub fn bad_body_kind(k: &str) -> String {
        format!("body_kind `{k}`: one of {}", body_kind_names().join(", "))
    }
    /// `body: null` with a body kind that has a body.
    pub fn null_body_with_kind(kind: &str) -> String {
        format!("body: null (no body) but body_kind is {kind}")
    }
    /// A text body for a kind with none / rows.
    pub fn body_for_kind(kind: &str) -> String {
        format!("body: a {kind} body has no text (its rows are not editable here)")
    }
    /// `body` given with `body_kind: none`.
    pub const BODY_WITH_NONE: &str = "body: given but body_kind is none (null removes the body)";
    /// `field` still holds the mask but is not the masked saved value.
    pub fn holds_mask(field: &str) -> String {
        format!(
            "{field}: holds ******** but is not the masked saved value - send the real value (show --reveal) or the masked one unchanged"
        )
    }
    /// A new header whose value is the mask: there is no saved value.
    pub fn mask_for_new_header(name: &str) -> String {
        format!("headers `{name}`: ******** but the request has no header `{name}` to keep")
    }
    /// `auth` holds a key that is not `preset` / `bearer`.
    pub fn auth_unknown_key(key: &str) -> String {
        format!(
            "auth: unknown key `{key}` (one of {{\"preset\": \"<PREFIX>\"}} or {{\"bearer\": \"<token>\"}})"
        )
    }
    /// `auth` names both forms.
    pub const AUTH_BOTH: &str = "auth: preset or bearer, not both";
    /// `auth` is `{}`.
    pub const AUTH_NEITHER: &str =
        "auth: {} names no auth - give preset or bearer (null sends the saved auth)";
    /// `auth.<key>` is empty.
    pub fn auth_empty(key: &str) -> String {
        format!("auth.{key}: empty")
    }
    /// The bearer token holds the mask.
    pub const AUTH_BEARER_MASKED: &str =
        "auth.bearer: holds ******** - send the real token (a masked one is never sent)";
    /// A preset the profile does not define.
    pub fn auth_unknown_preset(prefix: &str, profile: &str, presets: &str) -> String {
        format!(
            "auth.preset `{prefix}`: no token preset `{prefix}` in profile {profile} ({presets})"
        )
    }
}

/// A parsed `--edit` (see the module docs). The `Debug` names the fields
/// given and the header names, never a value.
#[derive(Clone, Default, PartialEq)]
pub struct RequestEdit {
    /// Upper case, one of [`edit_methods`].
    pub method: Option<String>,
    pub url: Option<String>,
    /// In the order given; `None` removes.
    pub headers: Vec<(String, Option<String>)>,
    /// `Some(None)`: no body.
    pub body: Option<Option<String>>,
    pub body_kind: Option<BodyKind>,
    /// This send's auth (`None`: as saved).
    pub auth: Option<AuthOverride>,
}

impl fmt::Debug for RequestEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let given = |set: bool| if set { "<given>" } else { "-" };
        let headers: Vec<String> = self
            .headers
            .iter()
            .map(|(n, v)| match v {
                Some(_) => format!("{n}: <given>"),
                None => format!("{n}: <removed>"),
            })
            .collect();
        let body = match &self.body {
            None => "-",
            Some(None) => "<null>",
            Some(Some(_)) => "<given>",
        };
        f.debug_struct("RequestEdit")
            .field("method", &self.method)
            .field("url", &given(self.url.is_some()))
            .field("headers", &headers)
            .field("body", &body)
            .field("body_kind", &self.body_kind)
            .field("auth", &self.auth)
            .finish()
    }
}

/// `auth`'s value: `null` (as saved) or one of the two forms.
fn parse_auth(value: Ordered) -> Result<Option<AuthOverride>, String> {
    let fields = match value {
        Ordered::Null => return Ok(None),
        Ordered::Object(f) => f,
        other => {
            return Err(problem::wrong_type(
                "auth",
                "an object ({\"preset\": \"<PREFIX>\"} or {\"bearer\": \"<token>\"}) or null",
                other.kind(),
            ));
        }
    };
    let mut found: Option<AuthOverride> = None;
    for (k, v) in fields {
        if k != "preset" && k != "bearer" {
            return Err(problem::auth_unknown_key(&k));
        }
        if found.is_some() {
            return Err(problem::AUTH_BOTH.into());
        }
        let field = format!("auth.{k}");
        let Ordered::String(s) = v else {
            return Err(problem::wrong_type(&field, "a string", v.kind()));
        };
        let s = s.trim().to_string();
        if s.is_empty() {
            return Err(problem::auth_empty(&k));
        }
        if has_break(&s) {
            return Err(problem::line_break(&field));
        }
        found = Some(if k == "preset" {
            AuthOverride::Preset(s)
        } else {
            if s.contains(MASK) {
                return Err(problem::AUTH_BEARER_MASKED.into());
            }
            AuthOverride::Bearer(s)
        });
    }
    match found {
        Some(a) => Ok(Some(a)),
        None => Err(problem::AUTH_NEITHER.into()),
    }
}

/// A JSON value with its objects' keys in the order written.
enum Ordered {
    Null,
    Bool,
    Number,
    String(String),
    Array,
    Object(Vec<(String, Ordered)>),
}

impl Ordered {
    fn kind(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool => "a boolean",
            Self::Number => "a number",
            Self::String(_) => "a string",
            Self::Array => "an array",
            Self::Object(_) => "an object",
        }
    }
}

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Ordered, E> {
                Ok(Ordered::Null)
            }
            fn visit_none<E>(self) -> Result<Ordered, E> {
                Ok(Ordered::Null)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Ordered, E> {
                Ok(Ordered::Bool)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Ordered, E> {
                Ok(Ordered::Number)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Ordered, E> {
                Ok(Ordered::Number)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Ordered, E> {
                Ok(Ordered::Number)
            }
            fn visit_str<E>(self, s: &str) -> Result<Ordered, E> {
                Ok(Ordered::String(s.to_string()))
            }
            fn visit_string<E>(self, s: String) -> Result<Ordered, E> {
                Ok(Ordered::String(s))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Ordered, A::Error> {
                while seq.next_element::<Ordered>()?.is_some() {}
                Ok(Ordered::Array)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Ordered>()? {
                    out.push((k, v));
                }
                Ok(Ordered::Object(out))
            }
        }
        d.deserialize_any(V)
    }
}

/// A token character of a header name (RFC 9110).
fn header_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
}

fn has_break(s: &str) -> bool {
    s.contains(['\r', '\n'])
}

impl RequestEdit {
    /// The edit in `text` (one JSON object), its shape checked; `Err` is
    /// the problem line (the part after `kludge: http send --edit: `).
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Err(EDIT_EMPTY.into());
        }
        let v: Ordered =
            serde_json::from_str(text).map_err(|e| problem::not_json(&e.to_string()))?;
        let Ordered::Object(fields) = v else {
            return Err(problem::not_an_object(v.kind()));
        };
        let mut edit = RequestEdit::default();
        let mut seen: Vec<String> = Vec::new();
        for (name, value) in fields {
            if seen.contains(&name) {
                return Err(problem::twice(&name));
            }
            seen.push(name.clone());
            match name.as_str() {
                "method" => {
                    let Ordered::String(m) = value else {
                        return Err(problem::wrong_type("method", "a string", value.kind()));
                    };
                    let up = m.trim().to_ascii_uppercase();
                    if !edit_methods().contains(&up.as_str()) {
                        return Err(problem::bad_method(&m));
                    }
                    edit.method = Some(up);
                }
                "url" => {
                    let Ordered::String(u) = value else {
                        return Err(problem::wrong_type("url", "a string", value.kind()));
                    };
                    let u = u.trim().to_string();
                    if u.is_empty() {
                        return Err(problem::EMPTY_URL.into());
                    }
                    if has_break(&u) {
                        return Err(problem::line_break("url"));
                    }
                    edit.url = Some(u);
                }
                "headers" => {
                    let Ordered::Object(rows) = value else {
                        return Err(problem::wrong_type(
                            "headers",
                            "an object of \"Name\": \"value\" or null",
                            value.kind(),
                        ));
                    };
                    for (h, v) in rows {
                        if !header_name_ok(&h) {
                            return Err(problem::bad_header_name(&h));
                        }
                        if edit.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(&h)) {
                            return Err(problem::header_twice(&h));
                        }
                        let field = format!("headers `{h}`");
                        let v = match v {
                            Ordered::Null => None,
                            Ordered::String(s) if has_break(&s) => {
                                return Err(problem::line_break(&field));
                            }
                            Ordered::String(s) => Some(s),
                            other => {
                                return Err(problem::wrong_type(
                                    &field,
                                    "a string or null",
                                    other.kind(),
                                ));
                            }
                        };
                        edit.headers.push((h, v));
                    }
                }
                "body" => {
                    edit.body = Some(match value {
                        Ordered::Null => None,
                        Ordered::String(s) => Some(s),
                        other => {
                            return Err(problem::wrong_type(
                                "body",
                                "a string or null",
                                other.kind(),
                            ));
                        }
                    });
                }
                "body_kind" => {
                    let Ordered::String(k) = value else {
                        return Err(problem::wrong_type("body_kind", "a string", value.kind()));
                    };
                    let kind = BODY_KINDS
                        .iter()
                        .find(|b| body_kind_name(**b) == k.trim())
                        .copied()
                        .ok_or_else(|| problem::bad_body_kind(&k))?;
                    edit.body_kind = Some(kind);
                }
                "auth" => edit.auth = parse_auth(value)?,
                other => return Err(problem::unknown_field(other)),
            }
        }
        match (&edit.body, edit.body_kind) {
            (Some(None), Some(k)) if k != BodyKind::None => {
                return Err(problem::null_body_with_kind(&body_kind_name(k)));
            }
            (Some(Some(_)), Some(BodyKind::None)) => return Err(problem::BODY_WITH_NONE.into()),
            (Some(Some(_)), Some(k @ (BodyKind::Form | BodyKind::Multipart))) => {
                return Err(problem::body_for_kind(&body_kind_name(k)));
            }
            _ => {}
        }
        Ok(edit)
    }

    /// The fields it changes, by name (a stderr line: header names, never
    /// a value).
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.method.is_some() {
            parts.push("method".into());
        }
        if self.url.is_some() {
            parts.push("url".into());
        }
        if !self.headers.is_empty() {
            let names: Vec<&str> = self.headers.iter().map(|(n, _)| n.as_str()).collect();
            parts.push(format!("headers {}", names.join(", ")));
        }
        if self.body.is_some() {
            parts.push("body".into());
        }
        if self.body_kind.is_some() {
            parts.push("body_kind".into());
        }
        if let Some(a) = &self.auth {
            parts.push(format!("auth ({})", a.label()));
        }
        if parts.is_empty() {
            "nothing".into()
        } else {
            parts.join(", ")
        }
    }
}

/// A request's editable fields as `kludge http show --json` gives them
/// (`edit`): unresolved (`{{KEY}}` kept), secrets masked unless revealed
/// - the form [`RequestEdit`] reads back.
#[derive(Clone, Debug, Serialize)]
pub struct EditableRequest {
    pub method: String,
    /// As saved (the Params rows are not in it; they are sent too).
    pub url: String,
    /// The request's own headers, in order (inherited ones are not here).
    pub headers: Vec<EditableHeader>,
    /// The text body: a string for raw / json / graphql (the query), `null`
    /// for none; left out for form / multipart (rows, not editable here).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Option<String>>,
    /// [`BODY_KIND_NAMES`].
    pub body_kind: String,
    /// The effective auth (output only: `--edit` takes `auth` in the two
    /// forms [`AuthOverride`] reads, never this).
    pub auth: EditableAuth,
}

/// `show --json`'s `edit.auth` (7.7): the auth a send would use, its
/// `Inherit` resolved - never a credential.
#[derive(Clone, Debug, Serialize)]
pub struct EditableAuth {
    /// One of `none bearer basic api_key oauth2 digest ntlm awsv4`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The effective token preset's prefix, if any.
    pub preset: Option<String>,
    /// `request`, `folder <path>` or `collection <name>`
    /// (`inherit::auth_origin`).
    pub from: String,
    /// `********` when a literal bearer / OAuth access token is stored,
    /// else `null` - never the value, `--reveal` or not.
    pub token: Option<String>,
}

/// An auth kind's name in [`EditableAuth::kind`] (`Inherit` left over:
/// nothing inherited, so `none`).
pub fn auth_kind_name(k: crate::AuthKind) -> &'static str {
    use crate::AuthKind as K;
    match k {
        K::None | K::Inherit => "none",
        K::Bearer => "bearer",
        K::Basic => "basic",
        K::ApiKey => "api_key",
        K::OAuth2 => "oauth2",
        K::Digest => "digest",
        K::Ntlm => "ntlm",
        K::AwsV4 => "awsv4",
    }
}

/// One header of [`EditableRequest`].
#[derive(Clone, Debug, Serialize)]
pub struct EditableHeader {
    pub name: String,
    pub value: String,
    pub enabled: bool,
}

/// Whether `v` is nothing but `{{KEY}}` placeholders (and white space): a
/// placeholder names a profile value, it is not one.
fn only_placeholders(v: &str) -> bool {
    let mut rest = v;
    let mut any = false;
    while let Some(i) = rest.find("{{") {
        if !rest[..i].trim().is_empty() {
            return false;
        }
        let Some(j) = rest[i..].find("}}") else {
            return false;
        };
        any = true;
        rest = &rest[i + j + 2..];
    }
    any && rest.trim().is_empty()
}

/// Header `name: value` as `show --json`'s `edit` gives it: as it is when
/// it is only placeholders (an `Authorization` scheme before them
/// counted), else the `show` rule ([`crate::headless::masked_header`]),
/// else every secret value in `secrets` masked.
pub(crate) fn edit_masked_header(name: &str, value: &str, secrets: &[String]) -> String {
    let auth = name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization");
    let after_scheme = match value.split_once(' ') {
        Some((_, rest)) if auth => rest,
        _ => value,
    };
    if only_placeholders(value) || only_placeholders(after_scheme) {
        return value.to_string();
    }
    crate::headless::masked_header(name, value)
        .unwrap_or_else(|| crate::headless::mask_values(value, secrets))
}

/// A saved URL as `show --json`'s `edit` gives it: every secret value
/// masked, then every secret-named query value (`mask_query`) except one
/// that is only placeholders.
pub(crate) fn edit_masked_url(url: &str, secrets: &[String]) -> String {
    let url = crate::headless::mask_values(url, secrets);
    let masked = kludge_storage::mask_query(&url);
    let (Some((_, q)), Some((base, mq))) = (url.split_once('?'), masked.split_once('?')) else {
        return masked;
    };
    let pairs: Vec<String> = q
        .split('&')
        .zip(mq.split('&'))
        .map(|(orig, m)| match orig.split_once('=') {
            Some((_, v)) if only_placeholders(v) => orig.to_string(),
            _ => m.to_string(),
        })
        .collect();
    format!("{base}?{}", pairs.join("&"))
}

/// A body as `show --json`'s `edit` gives it: every secret value masked,
/// then `history show`'s rule ([`crate::headless::masked_body`]), a JSON
/// string that is only placeholders kept.
pub(crate) fn edit_masked_body(body: &str, secrets: &[String]) -> String {
    let body = crate::headless::mask_values(body, secrets);
    crate::headless::masked_body_keeping(&body, only_placeholders).0
}

/// `given` for a field whose value would otherwise be `current`: `current`
/// when `given` is its masked form (or `MASK` itself, when `mask_alone`),
/// refused when it still holds the mask, else `given`.
fn passthrough(
    given: &str,
    current: &str,
    masked: impl FnOnce(&str) -> String,
    mask_alone: bool,
    field: &str,
) -> Result<String, String> {
    if given == current || (mask_alone && given == MASK) || given == masked(current) {
        return Ok(current.to_string());
    }
    if given.contains(MASK) {
        return Err(problem::holds_mask(field));
    }
    Ok(given.to_string())
}

impl HttpTab {
    /// The live request's effective auth as `show --json` gives it
    /// ([`EditableAuth`]).
    pub(crate) fn editable_auth(&self) -> EditableAuth {
        let place = self.current_place();
        let folder = place.as_ref().map(|(_, f)| f.clone()).unwrap_or_default();
        let c = place.and_then(|(col, _)| self.collections.get(col));
        let (_, eff) = crate::inherit::effective(c, &folder, &[], &self.auth);
        let from = if self.auth.kind != crate::AuthKind::Inherit {
            "request".to_string()
        } else {
            match c.and_then(|c| crate::inherit::auth_origin(c, &folder).map(|f| (c, f))) {
                Some((c, f)) if f.is_empty() => format!("collection {}", c.name),
                Some((_, f)) => format!("folder {f}"),
                None => "request".to_string(),
            }
        };
        let literal =
            |s: &str| (!s.trim().is_empty() && !only_placeholders(s)).then(|| MASK.to_string());
        let token = match eff.kind {
            crate::AuthKind::Bearer => literal(&eff.bearer_token),
            crate::AuthKind::OAuth2 => literal(&eff.oauth.access_token),
            _ => None,
        };
        let preset = eff.preset.trim();
        EditableAuth {
            kind: auth_kind_name(eff.kind).to_string(),
            preset: (!preset.is_empty()).then(|| preset.to_string()),
            from,
            token,
        }
    }

    /// The live request's editable form (`show --json`'s `edit`), masked
    /// with `secrets` unless `reveal`.
    pub(crate) fn editable_request(&self, secrets: &[String], reveal: bool) -> EditableRequest {
        let headers = self
            .headers
            .iter()
            .map(|h| EditableHeader {
                name: h.key.clone(),
                value: if reveal {
                    h.value.clone()
                } else {
                    edit_masked_header(&h.key, &h.value, secrets)
                },
                enabled: h.enabled,
            })
            .collect();
        let text = |s: &str| {
            if reveal {
                s.to_string()
            } else {
                edit_masked_body(s, secrets)
            }
        };
        let body = match self.body_kind {
            BodyKind::None => Some(None),
            BodyKind::Form | BodyKind::Multipart => None,
            BodyKind::Raw | BodyKind::Json | BodyKind::GraphQL => Some(Some(text(&self.body))),
        };
        EditableRequest {
            method: METHODS[self.method_idx.min(METHODS.len() - 1)].to_string(),
            url: if reveal {
                self.url.clone()
            } else {
                edit_masked_url(&self.url, secrets)
            },
            headers,
            body,
            body_kind: body_kind_name(self.body_kind),
            auth: self.editable_auth(),
        }
    }

    /// Apply `edit` to the live request of collection `col` (module docs);
    /// every check runs before anything changes. `Err`: the problem line.
    pub(crate) fn apply_edit(&mut self, col: usize, edit: &RequestEdit) -> Result<(), String> {
        let secrets = self.secret_values(col);
        let method_idx = match &edit.method {
            Some(m) => Some(
                METHODS
                    .iter()
                    .position(|x| x == m)
                    .ok_or_else(|| problem::bad_method(m))?,
            ),
            None => None,
        };
        let url = match &edit.url {
            Some(u) => Some(passthrough(
                u,
                &self.url,
                |c| edit_masked_url(c, &secrets),
                false,
                "url",
            )?),
            None => None,
        };
        let mut headers = self.headers.clone();
        for (name, value) in &edit.headers {
            let same = |h: &KvPair| h.key.eq_ignore_ascii_case(name);
            let Some(v) = value else {
                headers.retain(|h| !same(h));
                continue;
            };
            let field = format!("headers `{name}`");
            match headers.iter().position(same) {
                Some(i) => {
                    let key = headers[i].key.clone();
                    let v = passthrough(
                        v,
                        &headers[i].value,
                        |c| edit_masked_header(&key, c, &secrets),
                        true,
                        &field,
                    )?;
                    headers[i].value = v;
                    headers[i].enabled = true;
                    let mut n = 0;
                    headers.retain(|h| {
                        n += 1;
                        n - 1 <= i || !same(h)
                    });
                }
                None if v == MASK => return Err(problem::mask_for_new_header(name)),
                None if v.contains(MASK) => return Err(problem::holds_mask(&field)),
                None => headers.push(KvPair {
                    key: name.clone(),
                    value: v.clone(),
                    enabled: true,
                    secret: false,
                }),
            }
        }
        // This send's auth: a preset must be one the profile defines (its
        // prefix as the profile names it).
        let auth = match &edit.auth {
            Some(AuthOverride::Preset(p)) => {
                let found = self.discovered_presets();
                let want = kludge_oauth::normalize_prefix(p);
                match found
                    .iter()
                    .find(|x| want.as_deref() == Some(x.prefix.as_str()))
                {
                    Some(x) => Some(AuthOverride::Preset(x.prefix.clone())),
                    None => {
                        return Err(problem::auth_unknown_preset(
                            p,
                            &self.env_active,
                            &crate::headless::preset_list(&found),
                        ));
                    }
                }
            }
            other => other.clone(),
        };
        let mut kind = edit.body_kind.unwrap_or(self.body_kind);
        let body = match &edit.body {
            None => None,
            Some(None) => {
                kind = BodyKind::None;
                Some(String::new())
            }
            Some(Some(b)) => {
                if matches!(kind, BodyKind::Form | BodyKind::Multipart) {
                    return Err(problem::body_for_kind(&body_kind_name(kind)));
                }
                if kind == BodyKind::None {
                    kind = BodyKind::Raw;
                }
                Some(passthrough(
                    b,
                    &self.body,
                    |c| edit_masked_body(c, &secrets),
                    false,
                    "body",
                )?)
            }
        };
        if let Some(i) = method_idx {
            self.method_idx = i;
        }
        if let Some(u) = url {
            self.url = u;
        }
        self.headers = headers;
        self.headers_cursor = self
            .headers_cursor
            .min(self.headers.len().saturating_sub(1));
        if let Some(b) = body {
            self.body = b;
        }
        self.body_kind = kind;
        self.send_auth = auth;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_names_are_the_saved_ones() {
        assert_eq!(body_kind_names(), BODY_KIND_NAMES);
        for k in BODY_KINDS {
            let back: BodyKind =
                serde_json::from_value(serde_json::Value::String(body_kind_name(*k))).unwrap();
            assert_eq!(back, *k);
        }
    }

    #[test]
    fn parse_keeps_the_header_order_and_reads_every_field() {
        let e = RequestEdit::parse(
            r#"{"method":"post","url":" http://x/{{A}} ","headers":{"Zeta":"1","alpha":null,"Mid":"{{K}}"},"body":"{}","body_kind":"json"}"#,
        )
        .unwrap();
        assert_eq!(e.method.as_deref(), Some("POST"));
        assert_eq!(e.url.as_deref(), Some("http://x/{{A}}"));
        let names: Vec<&str> = e.headers.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Zeta", "alpha", "Mid"]);
        assert_eq!(e.headers[1].1, None);
        assert_eq!(e.body, Some(Some("{}".into())));
        assert_eq!(e.body_kind, Some(BodyKind::Json));
        assert_eq!(RequestEdit::parse("{}").unwrap(), RequestEdit::default());
        assert_eq!(
            RequestEdit::parse(r#"{"body":null}"#).unwrap().body,
            Some(None)
        );
    }

    #[test]
    fn every_bad_shape_is_one_line_naming_the_field() {
        let err = |t: &str| RequestEdit::parse(t).unwrap_err();
        assert_eq!(err("  \n"), EDIT_EMPTY);
        assert!(err("{").starts_with("not JSON ("), "{}", err("{"));
        assert_eq!(err("[1]"), problem::not_an_object("an array"));
        assert_eq!(err(r#"{"nope":1}"#), problem::unknown_field("nope"));
        assert_eq!(err(r#"{"url":"a","url":"b"}"#), problem::twice("url"));
        assert_eq!(
            err(r#"{"method":1}"#),
            problem::wrong_type("method", "a string", "a number")
        );
        assert_eq!(err(r#"{"method":"WS"}"#), problem::bad_method("WS"));
        assert_eq!(err(r#"{"method":"FETCH"}"#), problem::bad_method("FETCH"));
        assert_eq!(err(r#"{"url":"  "}"#), problem::EMPTY_URL);
        assert_eq!(err(r#"{"url":"a\nb"}"#), problem::line_break("url"));
        assert_eq!(
            err(r#"{"headers":[]}"#),
            problem::wrong_type(
                "headers",
                "an object of \"Name\": \"value\" or null",
                "an array"
            )
        );
        assert_eq!(
            err(r#"{"headers":{"A":true}}"#),
            problem::wrong_type("headers `A`", "a string or null", "a boolean")
        );
        assert_eq!(
            err(r#"{"headers":{"A B":"x"}}"#),
            problem::bad_header_name("A B")
        );
        assert_eq!(
            err(r#"{"headers":{"A":"x","a":"y"}}"#),
            problem::header_twice("a")
        );
        assert_eq!(
            err(r#"{"headers":{"A":"x\r\nB: y"}}"#),
            problem::line_break("headers `A`")
        );
        assert_eq!(
            err(r#"{"body":{}}"#),
            problem::wrong_type("body", "a string or null", "an object")
        );
        assert_eq!(err(r#"{"body_kind":"xml"}"#), problem::bad_body_kind("xml"));
        assert_eq!(
            err(r#"{"body":null,"body_kind":"json"}"#),
            problem::null_body_with_kind("json")
        );
        assert_eq!(
            err(r#"{"body":"a","body_kind":"none"}"#),
            problem::BODY_WITH_NONE
        );
        assert_eq!(
            err(r#"{"body":"a","body_kind":"form"}"#),
            problem::body_for_kind("form")
        );
    }

    #[test]
    fn the_debug_names_fields_never_values() {
        let e = RequestEdit::parse(
            r#"{"url":"http://u/?token=url-secret-1","headers":{"Authorization":"Bearer hdr-secret-2","X-Old":null},"body":"body-secret-3"}"#,
        )
        .unwrap();
        let d = format!("{e:?}");
        for s in ["url-secret-1", "hdr-secret-2", "body-secret-3"] {
            assert!(!d.contains(s), "{d}");
        }
        assert!(d.contains("Authorization: <given>"), "{d}");
        assert!(d.contains("X-Old: <removed>"), "{d}");
        assert_eq!(e.summary(), "url, headers Authorization, X-Old, body");
    }

    #[test]
    fn placeholders_are_not_masked_literals_are() {
        let s = vec!["k-very-secret-1".to_string()];
        assert_eq!(
            edit_masked_header("X-Api-Key", "{{API_KEY}}", &s),
            "{{API_KEY}}"
        );
        assert_eq!(
            edit_masked_header("Authorization", "Bearer {{TOKEN}}", &s),
            "Bearer {{TOKEN}}"
        );
        assert_eq!(edit_masked_header("X-Api-Key", "abc", &s), MASK);
        assert_eq!(
            edit_masked_header("Authorization", "Bearer abc123", &s),
            format!("Bearer {MASK}")
        );
        assert_eq!(edit_masked_header("X-Trace", "k-very-secret-1", &s), MASK);
        assert_eq!(edit_masked_header("X-Trace", "t-1", &s), "t-1");
        assert_eq!(
            edit_masked_url("http://h/a?api_key={{API_KEY}}&token=lit&q=1", &s),
            format!("http://h/a?api_key={{{{API_KEY}}}}&token={MASK}&q=1")
        );
        assert_eq!(
            edit_masked_body(r#"{"password":"{{PW}}","secret":"lit","n":1}"#, &s),
            format!(r#"{{"password":"{{{{PW}}}}","secret":"{MASK}","n":1}}"#)
        );
        assert!(only_placeholders(" {{A}}{{B}} "));
        assert!(!only_placeholders("x{{A}}"));
        assert!(!only_placeholders("{{A"));
        assert!(!only_placeholders(""));
    }
}
