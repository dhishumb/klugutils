//! Edit and send (3.18.0, plan `docs/plans/pluck-http.md`): "can i edit
//! the request/headers when i send?" A form over a saved request, opened
//! with `Ctrl+Shift+Enter`: its method, URL, headers (a row each: add,
//! remove, edit) and body (pretty when it is JSON). `Ctrl+Enter` sends it
//! once: `kludge http send <path> -i --json --edit -` (Kludge 7.3.0), a
//! JSON object on stdin (never in argv, where `ps` sees it), `{"method"?,
//! "url"?, "headers"?: {"Name": "value" | null}, "body"?: "…" | null,
//! "body_kind"?}`, with only what changed (`{}`: as saved). A header set
//! to `null` is removed.
//!
//! The form starts from `http show <path> --json`'s `edit` object: the
//! request as saved (`{{KEY}}` kept, only its own headers), masked by
//! Kludge (never `--reveal`). A value sent back exactly as Kludge masked
//! it keeps the saved one, so a field left alone is simply not sent; a
//! changed value that still holds `********` is refused here ("this field
//! holds a secret; edit it in Kludge"), as Kludge would (exit 2). The
//! headers a collection or folder adds are listed read-only. A form or
//! multipart body is read-only. Kludge's refusal (exit 2, `kludge: http
//! send --edit: …`) shows under the form, which stays open; nothing is
//! saved to Kludge, and the form's footer says so.
//!
//! 3.24.0 (Kludge 7.7.0): "when i use a preset token it shows up ans
//! authorization with token on call. what if i want to manually change it
//! to a different type at run time?" The form's first row is Auth, Left
//! and Right cycling: As saved (`edit.auth`: `bearer (preset QA, from
//! collection Orders)`), each other usable token preset (`http presets
//! --json`), or Paste a token (a password field, the token-like clip
//! copied last already in it). Its choice goes in the patch as `"auth":
//! {"preset": P}` or `{"bearer": T}`, for this one send, never saved; the
//! token is in the stdin patch only. Off As saved, a hand edit of the
//! `Authorization` header is moot (Kludge's auth wins): that row is dim,
//! "set by Auth". Before 7.7.0 there is no Auth row.
//!
//! 3.30.0: "when using http once i get to the point where i see the
//! request i am trying to run, i cant edit it at run time" (the user,
//! after Enter on a request, then Ctrl+Enter). Enter on a request, a flow
//! or `As saved` opens this form (Ctrl+Shift+Enter and Shift+Enter still
//! do); left alone, Ctrl+Enter sends `{}`, as Enter then Ctrl+Enter did.
//! The request as sent (`http show`, resolved, masked) is `Ctrl+d` away,
//! and Esc there comes back to the form as it was typed.
//!
//! 3.31.0 (plan `docs/plans/pluck-provider-edit-save.md`): "if i load a
//! provider and edit it. it can be saved if i choose to" (the user). A
//! provider opens this form over the runprovider request (`http show
//! <runprovider> --json`), its body the provider's (`providers show <name>
//! --json`: the saved entry's, else the schema's), titled `provider-001 ·
//! body from the schema`. Ctrl+Enter sends `--provider <name> --edit -`:
//! Kludge fills the provider's body first, then applies the edit, so a
//! changed body wins; left alone, `{}`. Ctrl+s saves the body, and only
//! it, as the provider's entry (`http providers save <name> - --json`,
//! Kludge 8.4.0, the body on stdin): over an entry that is there, the
//! first Ctrl+s asks under the form and the second writes; Esc keeps it.
//! Sending never saves; saving never sends.

use serde::Deserialize;
use zeroize::Zeroizing;

use super::json;
use super::link::{self, ClipToken, PresetChoice};
use crate::sources::Waker;
use crate::sources::kludge::{
    Item, KLUDGE_MASK, Kids, KludgeSource, LIST_TIMEOUT, Load, Payload, RUN_ID, Target, call,
    call_in, lock, read,
};

/// What a changed field that still holds a mask is told.
pub const SECRET_FIELD: &str = "this field holds a secret; edit it in Kludge";
/// Ctrl+s with an empty body (Kludge would refuse it, exit 2).
pub const EMPTY_BODY: &str = "an empty body is not saved; type one first";
/// The methods Kludge's `--edit` takes (any case).
pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
/// Kludge's refusal of an edit (exit 2): its one stderr line starts so.
pub const REFUSED: &str = "kludge: http send --edit:";

/// What a header row or the form's text fields are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditField {
    /// The Auth row (Kludge 7.7.0): Left and Right pick; no text.
    Auth,
    /// The token pasted for this send (Auth: Paste a token), hidden.
    AuthToken,
    Method,
    Url,
    HeaderName(usize),
    HeaderValue(usize),
    Body,
}

impl EditField {
    /// Single-line: Enter goes to the next field (the body takes
    /// newlines).
    pub fn single_line(self) -> bool {
        self != EditField::Body
    }

    pub fn header(self) -> Option<usize> {
        match self {
            EditField::HeaderName(i) | EditField::HeaderValue(i) => Some(i),
            _ => None,
        }
    }
}

/// The request as Kludge showed it for editing (masked).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Original {
    pub method: String,
    pub url: String,
    /// Its own headers: name, value, enabled.
    pub headers: Vec<(String, String, bool)>,
    /// None: no body (`none`), or a form or multipart one Kludge does
    /// not give as text.
    pub body: Option<String>,
    /// `none`, `raw`, `json`, `form`, `multipart`, `graph_q_l` ("" when
    /// Kludge did not say).
    pub body_kind: String,
    /// The headers a collection or folder adds (as sent, masked): shown
    /// read-only.
    pub inherited: Vec<(String, String)>,
    /// How it authenticates as saved (Kludge 7.7.0's `edit.auth`).
    pub auth: Option<SavedAuth>,
}

/// `edit.auth` (Kludge 7.7.0): the auth as saved, and where it comes
/// from. Its `token` (always `********` or null) is not read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct SavedAuth {
    /// none, bearer, basic, api_key, oauth2, digest, ntlm, awsv4.
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub preset: Option<String>,
    /// `request`, `folder <path>`, `collection <name>`.
    #[serde(default)]
    pub from: String,
}

impl SavedAuth {
    /// `bearer (preset QA, from collection Orders)`.
    pub fn words(&self) -> String {
        let kind = if self.kind.is_empty() {
            "none"
        } else {
            &self.kind
        };
        match (&self.preset, self.from.is_empty()) {
            (Some(p), false) => format!("{kind} (preset {p}, from {})", self.from),
            (Some(p), true) => format!("{kind} (preset {p})"),
            (None, false) => format!("{kind} (from {})", self.from),
            (None, true) => kind.to_string(),
        }
    }
}

/// The Auth row's choice for this send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthPick {
    /// As saved: nothing in the patch.
    Saved,
    /// `{"auth": {"preset": P}}`.
    Preset(String),
    /// `{"auth": {"bearer": T}}`, T pasted.
    Paste,
}

/// A token typed for one send: wiped when dropped, never printed.
#[derive(Clone, Default)]
pub struct TokenField(pub Zeroizing<String>);

impl std::fmt::Debug for TokenField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() {
            "\"\""
        } else {
            "********"
        })
    }
}

impl Original {
    /// A form or multipart body cannot take text.
    pub fn body_fixed(&self) -> bool {
        matches!(self.body_kind.as_str(), "form" | "multipart")
    }
}

/// One header row of the form; `orig`: the header it started as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderRow {
    pub name: String,
    pub value: String,
    pub orig: Option<usize>,
    /// Saved disabled (sending it by name enables it).
    pub off: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditState {
    Loading,
    Ready,
    Failed(String),
    /// Sent: the run view `id` is on its way (a refusal comes back here).
    Sending(u64),
}

/// A provider's form (3.31.0): the runprovider request with provider
/// `name`'s body; Ctrl+s saves the body as its entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderForm {
    pub name: String,
    /// Where the body came from (`providers show`'s `source`: `saved`,
    /// `schema`, `sample`, `text`, `empty`); None while it loads.
    pub source: Option<String>,
    /// Why Ctrl+s saves nothing with this Kludge (before 8.4.0); None:
    /// it saves.
    pub save_refused: Option<String>,
    /// The first Ctrl+s over a saved entry asked; the next one replaces
    /// it, Esc keeps it.
    pub asking: bool,
    /// A save on its way: the body saved, and the form's text it was.
    pub saving: Option<(String, String)>,
    /// The line under the form: the question, or how a save went.
    pub line: Option<String>,
}

impl ProviderForm {
    /// An entry is saved for it (Ctrl+s asks before replacing it).
    pub fn has_entry(&self) -> bool {
        self.source.as_deref() == Some("saved")
    }
}

/// `the saved entry`, `the schema` (Kludge's `source`: `saved`, `schema`,
/// `sample`, `text`, `empty`).
pub fn source_words(source: &str) -> String {
    match source {
        "saved" => "the saved entry".into(),
        "" => "Kludge".into(),
        s => format!("the {s}"),
    }
}

/// A provider form's title: `provider-001 · body from the schema`.
pub fn provider_title(name: &str, source: Option<&str>) -> String {
    match source {
        Some(s) => format!("{name} · body from {}", source_words(s)),
        None => name.to_string(),
    }
}

/// What the first Ctrl+s over a saved entry says.
pub fn replace_question(name: &str) -> String {
    format!("Ctrl+s again replaces the saved entry for {name} · Esc keeps it")
}

/// What Ctrl+s says with a Kludge before 8.4.0.
pub fn save_older(version: Option<(u32, u32, u32)>) -> String {
    let (a, b, c) = super::PROVIDER_SAVE;
    match version {
        Some((x, y, z)) => {
            format!("saving a provider needs Kludge {a}.{b}.{c} (this is {x}.{y}.{z})")
        }
        None => format!("saving a provider needs Kludge {a}.{b}.{c}"),
    }
}

/// `http providers show <name> --json`: the body Kludge fills, and where
/// it comes from.
pub fn provider_shown(text: &str) -> Result<(String, String), String> {
    #[derive(Deserialize)]
    struct Shown {
        #[serde(default)]
        source: String,
        #[serde(default)]
        body: String,
    }
    let s: Shown = serde_json::from_str(text).map_err(|e| format!("http providers show: {e}"))?;
    Ok((s.body, s.source))
}

/// `http providers save <name> - --json` (Kludge 8.4.0): `{name, saved,
/// replaced, bytes}`; the body is never in it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ProviderSaved {
    pub name: String,
    #[serde(default)]
    pub replaced: bool,
    #[serde(default)]
    pub bytes: u64,
}

pub fn provider_saved(text: &str) -> Result<ProviderSaved, String> {
    serde_json::from_str(text).map_err(|e| format!("http providers save: {e}"))
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(v: &[&str]) -> String {
    match v {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The line after a save: what Kludge did, or (something else changed in
/// the form) that only the body was saved.
pub fn saved_line(s: &ProviderSaved, unsaved: &[&str]) -> String {
    if !unsaved.is_empty() {
        return format!(
            "saved the body; {} changes are not saved",
            and_list(unsaved)
        );
    }
    let what = if s.replaced {
        "replaced the saved entry for"
    } else {
        "saved the body as the entry for"
    };
    format!("{what} {} ({} bytes)", s.name, s.bytes)
}

/// The form while it is open.
#[derive(Clone, Debug)]
pub struct EditSend {
    /// The request's node, its row's text.
    pub node: usize,
    pub title: String,
    pub seq: u64,
    pub state: EditState,
    pub orig: Original,
    pub method: String,
    pub url: String,
    pub headers: Vec<HeaderRow>,
    pub body: String,
    /// The body as the form first showed it (pretty when JSON): left so,
    /// it is not sent.
    pub body_start: String,
    /// What is wrong, under the field it is about (None: the form's).
    pub error: Option<(Option<EditField>, String)>,
    /// Kludge 7.7.0: the Auth row is there.
    pub auth_shown: bool,
    pub auth: AuthPick,
    pub token: TokenField,
    /// `http presets --json` (None: on its way).
    pub presets: Option<Result<Vec<PresetChoice>, String>>,
    /// The token-like clip copied last (what Paste a token starts with).
    pub clip: Option<ClipToken>,
    /// 3.31.0: a provider's form (the runprovider request, its body).
    pub provider: Option<ProviderForm>,
}

impl EditSend {
    fn new(node: usize, title: String, seq: u64) -> EditSend {
        EditSend {
            node,
            title,
            seq,
            state: EditState::Loading,
            orig: Original::default(),
            method: String::new(),
            url: String::new(),
            headers: Vec::new(),
            body: String::new(),
            body_start: String::new(),
            error: None,
            auth_shown: false,
            auth: AuthPick::Saved,
            token: TokenField::default(),
            presets: None,
            clip: None,
            provider: None,
        }
    }

    /// A provider's form (3.31.0).
    pub fn is_provider(&self) -> bool {
        self.provider.is_some()
    }

    /// Fill a provider's form: the runprovider request, its body the
    /// provider's (`source`: where it came from). Kludge's fill makes the
    /// body JSON, so a changed one never says its kind.
    pub fn fill_provider(&mut self, mut o: Original, body: String, source: String) {
        o.body = Some(body);
        o.body_kind = "json".into();
        self.fill(o);
        if let Some(p) = self.provider.as_mut() {
            self.title = provider_title(&p.name, Some(&source));
            p.source = Some(source);
        }
    }

    /// What changed besides the body (Ctrl+s saves only the body): `auth`,
    /// `method`, `header`, `URL`.
    pub fn unsaved_changes(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.auth_overrides() {
            v.push("auth");
        }
        if self.method.trim() != self.orig.method {
            v.push("method");
        }
        let headers = self.headers.len() != self.orig.headers.len()
            || self.headers.iter().enumerate().any(|(i, h)| {
                let (k, val, _) = &self.orig.headers[i];
                h.orig != Some(i) || h.name.trim() != k || h.value != *val
            });
        if headers {
            v.push("header");
        }
        if self.url.trim() != self.orig.url {
            v.push("URL");
        }
        v
    }

    /// The body Ctrl+s saves: Kludge's own when left as shown (pretty is
    /// only how the form shows it), else as typed. Err: why not.
    pub fn body_to_save(&self) -> Result<String, (Option<EditField>, String)> {
        let body = if self.body == self.body_start {
            self.orig.body.clone().unwrap_or_default()
        } else {
            self.body.clone()
        };
        if body.trim().is_empty() {
            return Err((Some(EditField::Body), EMPTY_BODY.into()));
        }
        if body.contains(KLUDGE_MASK) {
            return Err((Some(EditField::Body), SECRET_FIELD.into()));
        }
        Ok(body)
    }

    /// The Auth row's choices: As saved, each usable preset (not the one
    /// saved), Paste a token.
    pub fn auth_choices(&self) -> Vec<AuthPick> {
        let saved = self.orig.auth.as_ref().and_then(|a| a.preset.clone());
        let mut v = vec![AuthPick::Saved];
        if let Some(Ok(list)) = &self.presets {
            v.extend(
                list.iter()
                    .filter(|p| p.unusable.is_none() && Some(&p.prefix) != saved.as_ref())
                    .map(|p| AuthPick::Preset(p.prefix.clone())),
            );
        }
        v.push(AuthPick::Paste);
        v
    }

    /// Left (`back`) or Right on the Auth row. Paste a token starts with
    /// the token-like clip copied last (hidden) when the field is empty.
    pub fn cycle_auth(&mut self, back: bool) {
        if !self.auth_shown {
            return;
        }
        let c = self.auth_choices();
        let i = c.iter().position(|a| *a == self.auth).unwrap_or(0);
        let n = c.len();
        self.auth = c[if back { (i + n - 1) % n } else { (i + 1) % n }].clone();
        if self.auth == AuthPick::Paste
            && self.token.0.is_empty()
            && let Some(clip) = &self.clip
        {
            self.token = TokenField(clip.value.clone());
        }
        if matches!(
            self.error,
            Some((Some(EditField::AuthToken | EditField::Auth), _))
        ) {
            self.error = None;
        }
    }

    /// The token field holds the clip (its words go under it).
    pub fn token_is_clip(&self) -> bool {
        !self.token.0.is_empty()
            && self
                .clip
                .as_ref()
                .is_some_and(|c| *c.value == *self.token.0)
    }

    /// The Auth row's words for its choice.
    pub fn auth_words(&self) -> String {
        match &self.auth {
            AuthPick::Saved => format!(
                "As saved: {}",
                self.orig
                    .auth
                    .as_ref()
                    .map_or_else(|| "as Kludge has it".to_string(), SavedAuth::words)
            ),
            AuthPick::Preset(p) => {
                let choice = match &self.presets {
                    Some(Ok(list)) => list.iter().find(|c| &c.prefix == p),
                    _ => None,
                };
                match choice {
                    Some(c) => format!("Preset {} ({}): {}", c.name, c.prefix, c.words),
                    None => format!("Preset {p}"),
                }
            }
            AuthPick::Paste => "Paste a token (bearer, this send only)".into(),
        }
    }

    /// The Auth row picks something else than as saved: Kludge's auth
    /// wins over an `Authorization` header typed here.
    pub fn auth_overrides(&self) -> bool {
        self.auth_shown && self.auth != AuthPick::Saved
    }

    /// Header row `i` is the `Authorization` header Auth sets.
    pub fn set_by_auth(&self, i: usize) -> bool {
        self.auth_overrides()
            && self
                .headers
                .get(i)
                .is_some_and(|h| h.name.trim().eq_ignore_ascii_case("authorization"))
    }

    /// Fill the form from what Kludge showed.
    pub fn fill(&mut self, o: Original) {
        self.method = o.method.clone();
        self.url = o.url.clone();
        self.headers = o
            .headers
            .iter()
            .enumerate()
            .map(|(i, (k, v, on))| HeaderRow {
                name: k.clone(),
                value: v.clone(),
                orig: Some(i),
                off: !on,
            })
            .collect();
        let body = o.body.clone().unwrap_or_default();
        self.body_start = json::pretty(&body).map_or(body, |p| p.text());
        self.body = self.body_start.clone();
        self.orig = o;
        self.state = EditState::Ready;
    }

    /// The fields top to bottom (a fixed body is not one).
    pub fn fields(&self) -> Vec<EditField> {
        let mut v = Vec::new();
        if self.auth_shown {
            v.push(EditField::Auth);
            if self.auth == AuthPick::Paste {
                v.push(EditField::AuthToken);
            }
        }
        v.extend([EditField::Method, EditField::Url]);
        for i in 0..self.headers.len() {
            v.push(EditField::HeaderName(i));
            v.push(EditField::HeaderValue(i));
        }
        if !self.orig.body_fixed() {
            v.push(EditField::Body);
        }
        v
    }

    pub fn text(&self, f: EditField) -> &str {
        match f {
            EditField::Auth => "",
            EditField::AuthToken => &self.token.0,
            EditField::Method => &self.method,
            EditField::Url => &self.url,
            EditField::HeaderName(i) => self.headers.get(i).map_or("", |h| &h.name),
            EditField::HeaderValue(i) => self.headers.get(i).map_or("", |h| &h.value),
            EditField::Body => &self.body,
        }
    }

    pub fn text_mut(&mut self, f: EditField) -> Option<&mut String> {
        Some(match f {
            EditField::Auth => return None,
            EditField::AuthToken => &mut *self.token.0,
            EditField::Method => &mut self.method,
            EditField::Url => &mut self.url,
            EditField::HeaderName(i) => &mut self.headers.get_mut(i)?.name,
            EditField::HeaderValue(i) => &mut self.headers.get_mut(i)?.value,
            EditField::Body if self.orig.body_fixed() => return None,
            EditField::Body => &mut self.body,
        })
    }

    /// A new header row at the end: its name field.
    pub fn add_header(&mut self) -> EditField {
        self.headers.push(HeaderRow {
            name: String::new(),
            value: String::new(),
            orig: None,
            off: false,
        });
        EditField::HeaderName(self.headers.len() - 1)
    }

    /// Remove header row `i`: the field to go to after.
    pub fn remove_header(&mut self, i: usize) -> EditField {
        if i < self.headers.len() {
            self.headers.remove(i);
        }
        match self.headers.len() {
            0 => EditField::Url,
            n => EditField::HeaderName(i.min(n - 1)),
        }
    }

    /// Whether field `f` holds Kludge's mask (a secret).
    pub fn masked(&self, f: EditField) -> bool {
        self.text(f).contains(KLUDGE_MASK)
    }

    /// The edit for `--edit -`: only what changed, keys in the form's
    /// order (`{}`: nothing did). Err: what is wrong, and the field.
    pub fn patch(&self) -> Result<String, (Option<EditField>, String)> {
        let q = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
        // A changed value still holding a mask: Kludge would refuse it.
        let secret = |f: EditField, v: &str| {
            if v.contains(KLUDGE_MASK) {
                Err((Some(f), SECRET_FIELD.to_string()))
            } else {
                Ok(())
            }
        };
        let mut parts: Vec<String> = Vec::new();
        // Auth first (Kludge 7.7.0): for this send only.
        if self.auth_shown {
            match &self.auth {
                AuthPick::Saved => {}
                AuthPick::Preset(p) => parts.push(format!("\"auth\":{{\"preset\":{}}}", q(p))),
                AuthPick::Paste => {
                    let t = self.token.0.trim();
                    if t.is_empty() {
                        return Err((
                            Some(EditField::AuthToken),
                            "paste a token, or Left/Right on Auth for another choice".into(),
                        ));
                    }
                    if t.contains(KLUDGE_MASK) {
                        return Err((Some(EditField::AuthToken), link::MASKED_TOKEN.into()));
                    }
                    parts.push(format!("\"auth\":{{\"bearer\":{}}}", q(t)));
                }
            }
        }
        let method = self.method.trim();
        if method != self.orig.method {
            if !METHODS.iter().any(|m| m.eq_ignore_ascii_case(method)) {
                return Err((
                    Some(EditField::Method),
                    format!("one of {}", METHODS.join(" ")),
                ));
            }
            parts.push(format!("\"method\":{}", q(method)));
        }
        let url = self.url.trim();
        if url != self.orig.url {
            if url.is_empty() || url.contains(['\n', '\r']) {
                return Err((Some(EditField::Url), "a URL on one line".into()));
            }
            secret(EditField::Url, url)?;
            parts.push(format!("\"url\":{}", q(url)));
        }
        let mut h: Vec<String> = Vec::new();
        for (i, (k, v, _)) in self.orig.headers.iter().enumerate() {
            match self.headers.iter().position(|r| r.orig == Some(i)) {
                None => h.push(format!("{}:null", q(k))),
                Some(at) => {
                    let r = &self.headers[at];
                    if r.name.trim() != k {
                        h.push(format!("{}:null", q(k)));
                        if !r.name.trim().is_empty() {
                            secret(EditField::HeaderValue(at), &r.value)?;
                            h.push(format!("{}:{}", q(r.name.trim()), q(&r.value)));
                        }
                    } else if r.value != *v {
                        secret(EditField::HeaderValue(at), &r.value)?;
                        h.push(format!("{}:{}", q(k), q(&r.value)));
                    }
                }
            }
        }
        for (at, r) in self.headers.iter().enumerate() {
            if r.orig.is_none() && !r.name.trim().is_empty() {
                secret(EditField::HeaderValue(at), &r.value)?;
                h.push(format!("{}:{}", q(r.name.trim()), q(&r.value)));
            }
        }
        if !h.is_empty() {
            parts.push(format!("\"headers\":{{{}}}", h.join(",")));
        }
        if !self.orig.body_fixed() && self.body != self.body_start {
            if self.body.trim().is_empty() {
                parts.push("\"body\":null".into());
            } else {
                secret(EditField::Body, &self.body)?;
                parts.push(format!("\"body\":{}", q(&self.body)));
                // A request that had no body: say what this one is.
                if matches!(self.orig.body_kind.as_str(), "" | "none") {
                    let kind = if json::pretty(&self.body).is_some() {
                        "json"
                    } else {
                        "raw"
                    };
                    parts.push(format!("\"body_kind\":\"{kind}\""));
                }
            }
        }
        Ok(format!("{{{}}}", parts.join(",")))
    }
}

/// `http show <path> --json`: its `edit` object (Kludge 7.3.0: the
/// request as saved, masked, its own headers `[{"name", "value",
/// "enabled"}]`), with the other headers as sent (`[[name, value]]`)
/// read-only; without one, the fields as sent.
pub fn shown(text: &str) -> Result<Original, String> {
    #[derive(Deserialize)]
    struct Named {
        name: String,
        #[serde(default)]
        value: String,
        #[serde(default = "yes")]
        enabled: bool,
    }
    fn yes() -> bool {
        true
    }
    #[derive(Deserialize)]
    struct Edit {
        #[serde(default)]
        method: String,
        #[serde(default)]
        url: String,
        #[serde(default)]
        headers: Vec<Named>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        body_kind: String,
        #[serde(default)]
        auth: Option<SavedAuth>,
    }
    #[derive(Deserialize)]
    struct Show {
        #[serde(default)]
        method: String,
        #[serde(default)]
        url: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
        #[serde(default)]
        body: String,
        #[serde(default)]
        edit: Option<Edit>,
    }
    let s: Show = serde_json::from_str(text).map_err(|e| format!("http show: {e}"))?;
    Ok(match s.edit {
        Some(e) => {
            let own = |k: &str| e.headers.iter().any(|h| h.name.eq_ignore_ascii_case(k));
            let inherited = s.headers.into_iter().filter(|(k, _)| !own(k)).collect();
            Original {
                method: e.method,
                url: e.url,
                headers: e
                    .headers
                    .into_iter()
                    .map(|h| (h.name, h.value, h.enabled))
                    .collect(),
                body: e.body,
                body_kind: e.body_kind,
                inherited,
                auth: e.auth,
            }
        }
        None => Original {
            method: s.method,
            url: s.url,
            headers: s.headers.into_iter().map(|(k, v)| (k, v, true)).collect(),
            body: (!s.body.is_empty()).then_some(s.body),
            body_kind: String::new(),
            inherited: Vec::new(),
            auth: None,
        },
    })
}

impl KludgeSource {
    /// Enter (3.30.0) or `Ctrl+Shift+Enter` on request node `n`: the
    /// form, filled once `http show --json` answers. Err: why it cannot
    /// (an older Kludge).
    pub fn begin_edit_send(&mut self, n: usize, wake: &Waker) -> Result<(), String> {
        if let Some(why) = self.edit_refused() {
            return Err(why);
        }
        // 3.26.0: a flow's form starts from the request as the flow makes
        // it (`http show <path> --entry <name>`), and sends with it.
        // 3.31.0: a provider's, from the runprovider request, its body the
        // provider's.
        let (path, entry, provider) = match self.nodes.get(n).map(|x| x.item.clone()) {
            Some(Item::Request { path }) => (path, None, None),
            Some(Item::Entry { path, name, .. }) => (path, Some(name), None),
            Some(Item::Provider { name, .. }) => match self.runprovider_path() {
                Some(path) => (path, None, Some(name)),
                None => return Err(self.runprovider_why()),
            },
            _ => return Err("only a saved request can be edited before it is sent".into()),
        };
        self.edit_send_seq += 1;
        let seq = self.edit_send_seq;
        let title = match (&entry, &provider) {
            (Some(name), _) => format!("{path} · flow {name}"),
            (_, Some(name)) => provider_title(name, None),
            _ => self.nodes[n].text.clone(),
        };
        let mut form = EditSend::new(n, title, seq);
        if let Some(name) = &provider {
            let save_refused = match self.version {
                Some(v) if v >= super::PROVIDER_SAVE => None,
                v => Some(save_older(v)),
            };
            form.provider = Some(ProviderForm {
                name: name.clone(),
                save_refused,
                ..ProviderForm::default()
            });
        }
        // Kludge 7.7.0: the Auth row, its presets listed now.
        if self.link_ok() == Some(true) {
            form.auth_shown = true;
            form.clip = self.clip_token.clone();
            let profile = self.pflag();
            self.spawn(Target::EditPresets(seq), wake, move |r| {
                Payload::Choices(link::presets_call(r, &profile))
            });
        }
        self.edit_send = Some(form);
        let mut args: Vec<String> = ["http", "show", &path]
            .iter()
            .map(|s| s.to_string())
            .collect();
        if let Some(name) = entry {
            args.extend(["--entry".to_string(), name]);
        }
        args.push("--json".into());
        args.extend(self.pflag());
        let Some(name) = provider else {
            self.spawn(Target::EditShown(seq), wake, move |r| {
                Payload::EditShown(
                    call(r, &args, LIST_TIMEOUT, None).and_then(|o| read(&args, shown(&o.text))),
                )
            });
            return Ok(());
        };
        // A provider: the request, then the body Kludge fills (one after
        // the other: the form is ready once both are here).
        let mut body_args: Vec<String> = ["http", "providers", "show", &name, "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        body_args.extend(self.pflag());
        self.spawn(Target::EditShown(seq), wake, move |r| {
            let got = call(r, &args, LIST_TIMEOUT, None)
                .and_then(|o| read(&args, shown(&o.text)))
                .and_then(|o| {
                    call(r, &body_args, LIST_TIMEOUT, None)
                        .and_then(|b| read(&body_args, provider_shown(&b.text)))
                        .map(|(body, source)| (o, body, source))
                });
            Payload::EditProvider(got)
        });
        Ok(())
    }

    /// Ctrl+s in a provider's form (3.31.0): save its body as the
    /// provider's entry (`http providers save <name> - --json`, the body
    /// on stdin, never in argv). Over a saved entry the first press asks
    /// and the second writes. Ok: the line under the form; Err: why
    /// nothing ran (also under the form).
    pub fn save_provider(&mut self, wake: &Waker) -> Result<String, String> {
        self.receive();
        let profile = self.pflag();
        let Some(f) = self.edit_send.as_mut() else {
            return Err("nothing to save".into());
        };
        let refused = match (&f.state, &f.provider) {
            (_, None) => Some("only a provider's body is saved here".to_string()),
            (EditState::Loading, _) => Some("loading the provider; a moment".into()),
            (EditState::Failed(e), _) => Some(e.clone()),
            (_, Some(p)) if p.saving.is_some() => Some("saving…".into()),
            (_, Some(p)) => p.save_refused.clone(),
        };
        if let Some(why) = refused {
            f.error = Some((None, why.clone()));
            return Err(why);
        }
        let body = match f.body_to_save() {
            Ok(b) => b,
            Err((at, why)) => {
                f.error = Some((at, why.clone()));
                return Err(why);
            }
        };
        f.error = None;
        let shown = f.body.clone();
        let Some(p) = f.provider.as_mut() else {
            return Err("only a provider's body is saved here".into());
        };
        if p.has_entry() && !p.asking {
            p.asking = true;
            let q = replace_question(&p.name);
            p.line = Some(q.clone());
            return Ok(q);
        }
        p.asking = false;
        p.line = Some("saving…".into());
        p.saving = Some((body.clone(), shown));
        let name = p.name.clone();
        let seq = f.seq;
        let mut args: Vec<String> = ["http", "providers", "save", &name, "-", "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.extend(profile);
        self.spawn(Target::ProviderSave(seq), wake, move |r| {
            let got = call_in(r, &args, Some(body.as_bytes()), LIST_TIMEOUT)
                .and_then(|o| read(&args, provider_saved(&o.text)));
            Payload::ProviderSaved { name, got }
        });
        Ok("saving…".into())
    }

    /// Esc in a provider's form while Ctrl+s asks: the saved entry is
    /// kept (nothing ran). False: nothing was asked (Esc closes the form).
    pub fn keep_provider_entry(&mut self) -> bool {
        let Some(p) = self
            .edit_send
            .as_mut()
            .and_then(|f| f.provider.as_mut())
            .filter(|p| p.asking)
        else {
            return false;
        };
        p.asking = false;
        p.line = Some(format!("kept the saved entry for {}", p.name));
        true
    }

    /// How a save of provider `name`'s body went: the form (if it is the
    /// one that saved) says so; saved, it now reads from the saved entry,
    /// and Providers lists again (the saved marker).
    pub(in crate::sources) fn provider_saved(
        &mut self,
        seq: u64,
        name: String,
        got: Result<ProviderSaved, String>,
    ) {
        if got.is_ok() {
            self.reload_providers();
        }
        let Some(f) = self.edit_send.as_mut().filter(|f| f.seq == seq) else {
            if let Err(e) = got {
                self.status
                    .push(format!("{name}: {}", e.lines().next().unwrap_or("")));
            }
            return;
        };
        let unsaved = f.unsaved_changes();
        let Some(p) = f.provider.as_mut() else {
            return;
        };
        let saving = p.saving.take();
        match got {
            Ok(s) => {
                p.line = Some(saved_line(&s, &unsaved));
                p.source = Some("saved".into());
                f.title = provider_title(&p.name, p.source.as_deref());
                // Kludge now fills what was saved: left as it is, the
                // form sends `{}`.
                if let Some((body, shown)) = saving {
                    f.orig.body = Some(body);
                    f.body_start = shown;
                }
            }
            Err(e) => {
                p.line = None;
                f.error = Some((None, e.lines().next().unwrap_or("").to_string()));
            }
        }
    }

    /// Providers lists again (a save changed the saved marker), also when
    /// a listing is on its way (its answer is dropped).
    fn reload_providers(&mut self) {
        let Some(at) = self.find(&Item::Providers) else {
            return;
        };
        match self.nodes[at].kids {
            Kids::Lazy(Load::Ready { .. } | Load::Failed(_)) => {
                self.nodes[at].kids = Kids::Lazy(Load::Idle);
            }
            Kids::Lazy(Load::Loading) => {
                self.stale.insert(at);
            }
            _ => {}
        }
    }

    pub fn edit_form(&self) -> Option<&EditSend> {
        self.edit_send.as_ref()
    }

    pub fn edit_form_mut(&mut self) -> Option<&mut EditSend> {
        self.edit_send.as_mut()
    }

    /// The form goes (Esc, or the panel hid); nothing was sent.
    pub fn close_edit_form(&mut self) {
        self.edit_send = None;
    }

    /// Each frame the form shows: `http show`'s answer, and how a send
    /// went. Some(run view id): it went (the form is gone); a refusal
    /// stays in the form, under it.
    pub fn drive_edit_form(&mut self) -> Option<u64> {
        self.receive();
        let f = self.edit_send.as_ref()?;
        let EditState::Sending(id) = f.state else {
            return None;
        };
        let (ended, refused) = {
            let run = self.node_of(id).and_then(|n| self.runs.get(&n.item))?;
            let o = lock(&run.out);
            let refused = o
                .lines
                .iter()
                .find(|(err, l)| *err && l.trim_start().starts_with(REFUSED))
                .map(|(_, l)| l.trim().to_string());
            (o.end.is_some(), refused)
        };
        if !ended {
            return None;
        }
        match refused {
            Some(line) => {
                if let Some(f) = self.edit_send.as_mut() {
                    f.state = EditState::Ready;
                    f.error = Some((None, line));
                }
                None
            }
            None => {
                self.edit_send = None;
                Some(id)
            }
        }
    }

    /// `Ctrl+Enter` in the form: send it once with what changed (`{}`:
    /// as saved). Err: why not (the form says it under the field).
    pub fn submit_edit_send(&mut self, wake: &Waker) -> Result<(), String> {
        self.receive();
        let Some(f) = self.edit_send.as_mut() else {
            return Err("nothing to send".into());
        };
        match &f.state {
            EditState::Loading => return Err("loading the request; a moment".into()),
            EditState::Sending(_) => return Err("sending…".into()),
            EditState::Failed(e) => return Err(e.clone()),
            EditState::Ready => {}
        }
        let patch = match f.patch() {
            Ok(p) => p,
            Err((at, why)) => {
                f.error = Some((at, why.clone()));
                return Err(why);
            }
        };
        f.error = None;
        // A question about replacing a saved entry is moot once it sends.
        if let Some(p) = f.provider.as_mut().filter(|p| p.asking) {
            p.asking = false;
            p.line = None;
        }
        let n = f.node;
        let id = self
            .launch_edit(n, patch, wake)
            .ok_or_else(|| self.status.last().cloned().unwrap_or_default())?;
        if let Some(f) = self.edit_send.as_mut() {
            f.state = EditState::Sending(id);
        }
        debug_assert!(id & RUN_ID != 0);
        Ok(())
    }

    /// `http presets --json` for the form `seq`'s Auth row.
    pub(in crate::sources) fn edit_presets(&mut self, seq: u64, got: link::Choices) {
        if let Some(f) = self.edit_send.as_mut().filter(|f| f.seq == seq) {
            f.presets = Some(got.map(|(list, _)| list));
        }
    }

    /// A provider's form `seq`: the runprovider request, and the body
    /// Kludge fills (where it comes from).
    pub(in crate::sources) fn edit_provider_shown(
        &mut self,
        seq: u64,
        r: Result<(Original, String, String), String>,
    ) {
        let Some(f) = self.edit_send.as_mut().filter(|f| f.seq == seq) else {
            return;
        };
        match r {
            Ok((o, body, source)) => f.fill_provider(o, body, source),
            Err(e) => f.state = EditState::Failed(e.lines().next().unwrap_or("").to_string()),
        }
    }

    /// `http show`'s answer for the form `seq`.
    pub(in crate::sources) fn edit_shown(&mut self, seq: u64, r: Result<Original, String>) {
        let Some(f) = self.edit_send.as_mut().filter(|f| f.seq == seq) else {
            return;
        };
        match r {
            Ok(o) => f.fill(o),
            Err(e) => f.state = EditState::Failed(e.lines().next().unwrap_or("").to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOW: &str = include_str!("../testdata/kludge-7.3-http-show.json");

    fn form() -> EditSend {
        let mut f = EditSend::new(1, "POST echo".into(), 1);
        f.fill(shown(SHOW).unwrap());
        f
    }

    #[test]
    fn the_form_starts_from_kludges_edit_object_and_lists_the_rest_read_only() {
        let f = form();
        assert_eq!(
            f.url, "{{BASE}}/echo?token=********&q=1",
            "unresolved, masked"
        );
        assert_eq!(f.headers.len(), 4);
        assert_eq!(f.headers[1].value, "Bearer ********");
        assert!(f.headers[3].off, "saved disabled");
        assert_eq!(
            f.orig.inherited,
            [("X-Collection".to_string(), "from-the-folder".to_string())],
            "the headers not its own, from the wire form"
        );
        assert_eq!(
            f.body,
            "{\n  \"password\": \"********\",\n  \"name\": \"n\"\n}"
        );
        assert!(f.masked(EditField::Body) && f.masked(EditField::Url));
        assert_eq!(f.patch().as_deref(), Ok("{}"), "nothing changed: as saved");
        // Before 7.3.0 there was no `edit`: the fields as sent.
        let old = r#"{"method":"GET","url":"http://h/p","headers":[["A","b"]],"body":""}"#;
        let o = shown(old).unwrap();
        assert_eq!(o.headers, [("A".into(), "b".into(), true)]);
        assert_eq!(o.body, None);
        // A form body is read-only.
        let form_body = r#"{"method":"POST","url":"u","headers":[],"body":"","edit":
            {"method":"POST","url":"u","headers":[],"body_kind":"form"}}"#;
        let mut f = EditSend::new(1, "x".into(), 1);
        f.fill(shown(form_body).unwrap());
        assert!(!f.fields().contains(&EditField::Body));
        assert!(f.text_mut(EditField::Body).is_none());
    }

    #[test]
    fn only_what_changed_goes_in_the_patch_and_a_mask_is_never_sent_changed() {
        let mut f = form();
        f.method = "put".into();
        assert_eq!(f.patch().as_deref(), Ok(r#"{"method":"put"}"#));
        f.method = "FETCH".into();
        assert_eq!(f.patch().unwrap_err().0, Some(EditField::Method));
        f.method = "POST".into();
        // A header changed, one removed, one renamed, one added; the
        // masked one left alone is not sent.
        f.headers[0].value = "k2".into();
        f.remove_header(3);
        f.headers[2].name = "Accept".into();
        let new = f.add_header();
        *f.text_mut(new).unwrap() = "X-New".into();
        *f.text_mut(EditField::HeaderValue(3)).unwrap() = "yes".into();
        assert_eq!(
            f.patch().as_deref(),
            Ok(
                r#"{"headers":{"X-Keep":"k2","Content-Type":null,"Accept":"application/json","X-Off":null,"X-New":"yes"}}"#
            )
        );
        // A secret changed but still masked: refused here, as Kludge would.
        f.headers[1].value = "Bearer ******** x".into();
        assert_eq!(
            f.patch().unwrap_err(),
            (Some(EditField::HeaderValue(1)), SECRET_FIELD.to_string())
        );
        f.headers[1].value = "Bearer new-value".into();
        assert!(
            f.patch()
                .unwrap()
                .contains(r#""Authorization":"Bearer new-value""#)
        );
        // The URL and the body hold masks: changed, they are refused.
        let mut f = form();
        f.url = "{{BASE}}/echo?token=********&q=2".into();
        assert_eq!(f.patch().unwrap_err().0, Some(EditField::Url));
        f.url = "{{BASE}}/echo?q=2".into();
        assert_eq!(f.patch().as_deref(), Ok(r#"{"url":"{{BASE}}/echo?q=2"}"#));
        let mut f = form();
        f.body = f.body.replace("\"n\"", "\"m\"");
        assert_eq!(f.patch().unwrap_err().0, Some(EditField::Body));
        f.body = "{\"name\": \"m\"}".into();
        assert_eq!(f.patch().as_deref(), Ok(r#"{"body":"{\"name\": \"m\"}"}"#));
        f.body = "  ".into();
        assert_eq!(f.patch().as_deref(), Ok(r#"{"body":null}"#), "no body");
        // A request with no body given one: its kind said.
        let none = r#"{"method":"GET","url":"u","headers":[],"body":"","edit":
            {"method":"GET","url":"u","headers":[],"body":null,"body_kind":"none"}}"#;
        let mut f = EditSend::new(1, "x".into(), 1);
        f.fill(shown(none).unwrap());
        f.body = "{\"a\":1}".into();
        assert_eq!(
            f.patch().as_deref(),
            Ok(r#"{"body":"{\"a\":1}","body_kind":"json"}"#)
        );
        f.body = "plain".into();
        assert!(f.patch().unwrap().ends_with(r#""body_kind":"raw"}"#));
    }
}
