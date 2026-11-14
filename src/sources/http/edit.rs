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

use serde::Deserialize;
use zeroize::Zeroizing;

use super::json;
use super::link::{self, ClipToken, PresetChoice};
use crate::sources::Waker;
use crate::sources::kludge::{
    Item, KLUDGE_MASK, KludgeSource, LIST_TIMEOUT, Payload, RUN_ID, Target, call, lock, read,
};

/// What a changed field that still holds a mask is told.
pub const SECRET_FIELD: &str = "this field holds a secret; edit it in Kludge";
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
        }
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
        let (path, entry) = match self.nodes.get(n).map(|x| x.item.clone()) {
            Some(Item::Request { path }) => (path, None),
            Some(Item::Entry { path, name, .. }) => (path, Some(name)),
            _ => return Err("only a saved request can be edited before it is sent".into()),
        };
        self.edit_send_seq += 1;
        let seq = self.edit_send_seq;
        let title = match &entry {
            Some(name) => format!("{path} · flow {name}"),
            None => self.nodes[n].text.clone(),
        };
        let mut form = EditSend::new(n, title, seq);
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
        self.spawn(Target::EditShown(seq), wake, move |r| {
            Payload::EditShown(
                call(r, &args, LIST_TIMEOUT, None).and_then(|o| read(&args, shown(&o.text))),
            )
        });
        Ok(())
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
