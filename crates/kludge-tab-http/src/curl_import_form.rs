//! Importing a curl in the tab (8.6): one form, opened with the curl's
//! text from the sidebar's `I` picker (the clipboard row), the URL bar /
//! request pane's `I` (the clipboard), or the path form given a file
//! that holds a curl command.
//!
//! ```text
//! +- import curl: POST localhost:8002/api/v1/executeFlow/aaaa... -+
//! | collection  [cfaas]  curl                                     |
//! | name       [aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666]|
//! | replace    [ ]                                                |
//! |  Enter import   Tab next field   Esc cancel                   |
//! +---------------------------------------------------------------+
//! +- verdict -----------------------------------------------------+
//! | flow of cfaas/executeflow - FLOWID=aaaa...; body              |
//! +---------------------------------------------------------------+
//! ```
//!
//! The verdict is [`import_curl_matched`]'s dry run against the chosen
//! collection with the tab's HTTP profile: a **flow** (an entry of the
//! matched request: its captured vars, its body and headers), a new
//! request (with the nearest request and why it is not one), or the
//! refusal of a tie. The collection starts on the first one, in tree
//! order, the curl is a flow of; else the open request's / the cursor's;
//! else `curl`. The name starts as the verdict's (the first captured
//! value for a flow, `METHOD /path` for a request) and follows a new
//! verdict until it is typed into. `Enter` saves (the store's own sync
//! row writes), `Esc` cancels. The clipboard is read by the key handlers
//! only; the form takes the text.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_storage::MASK;
use kludge_tab_api::{Form, FormOutcome, HereKey};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use crate::import::{
    self, CURL_COLLECTION, CurlDone, CurlImportOpts, EntryImported, Near, import_curl_matched,
};
use crate::popup::Popup;
use crate::{HttpTab, StatusKind};

/// The form's fields.
const F_COLL: usize = 0;
const F_NAME: usize = 1;
const F_REPLACE: usize = 2;

/// The collection choice shows at most this many characters of names.
const CHOICE_WIDTH: usize = 46;

/// The `?` Here table while the form is open.
pub(crate) const CURL_IMPORT_HERE: &[HereKey] = &[
    (
        "t / Left / Right",
        "collection",
        "On the collection row: the next / previous collection; the verdict follows (a flow of a request, or a new request)",
    ),
    (
        "type",
        "name",
        "The flow's (entry's) name, or the new request's; starts as the verdict's and follows it until you type",
    ),
    (
        "t / y / n",
        "replace",
        "On the replace row: overwrite a flow (or request) of that name",
    ),
    ("Tab / Up / Down", "field", "Next / previous field"),
    (
        "Enter",
        "import",
        "Save it: a flow of the matched request (n on the request runs it), or a new request opened in its tab",
    ),
    ("Esc", "cancel", "Close the form, nothing saved"),
];

/// What the curl is to the chosen collection.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// A flow (an entry) of the matched request.
    Flow(EntryImported),
    /// A new request in `collection` (`created`: the collection is new).
    Request {
        collection: String,
        created: bool,
        /// `METHOD /path`.
        name: String,
        near: Option<Near>,
    },
    /// No import: a tie, or a curl kludge cannot read.
    Refused(String),
}

impl Verdict {
    /// The verdict line: `flow of cfaas/executeflow - FLOWID=...; 2
    /// headers, body` / `new request in cfaas` / `new request in cfaas -
    /// nearest cfaas/executeflow: segment 1: ...` / the refusal.
    pub(crate) fn line(&self) -> String {
        match self {
            Verdict::Flow(e) => format!(
                "flow of {} - {}; {}",
                e.matched,
                vars_text(&e.vars),
                crate::entries::what_it_holds(e.headers.len(), e.body)
            ),
            Verdict::Request {
                collection,
                created,
                near,
                ..
            } => {
                let mut s = format!("new request in {collection}");
                if *created {
                    s.push_str(" (a new collection)");
                }
                if let Some(n) = near {
                    s.push_str(&format!(" - nearest {}: {}", n.path, n.why));
                }
                s
            }
            Verdict::Refused(why) => why.clone(),
        }
    }

    /// The name the form starts with.
    fn default_name(&self) -> String {
        match self {
            Verdict::Flow(e) => e.entry.clone().unwrap_or_default(),
            Verdict::Request { name, .. } => name.clone(),
            Verdict::Refused(_) => String::new(),
        }
    }
}

/// `FLOWID=aaaa X=1`, a secret var's value masked (`is_secret_key`).
fn vars_text(vars: &[(String, String)]) -> String {
    if vars.is_empty() {
        return "no vars".into();
    }
    vars.iter()
        .map(|(k, v)| {
            let v = if kludge_storage::is_secret_key(k) && !v.is_empty() {
                MASK
            } else {
                v.as_str()
            };
            format!("{k}={v}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `POST localhost:8002/api/v1/executeFlow/...`: the method, then the
/// URL without its scheme, user, query or fragment, cut to 40 characters.
fn short_form(method: &str, url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let rest = match rest.find('/') {
        Some(slash) => match rest[..slash].rfind('@') {
            Some(at) => &rest[at + 1..],
            None => rest,
        },
        None => rest.rsplit('@').next().unwrap_or(rest),
    };
    let n = rest.chars().count();
    let shown = if n > 40 {
        format!("{}...", rest.chars().take(37).collect::<String>())
    } else {
        rest.to_string()
    };
    format!("{method} {shown}")
}

/// The open form.
pub(crate) struct CurlImport {
    /// The curl command (never shown, never logged: it may hold a token).
    text: String,
    /// The collections to choose from, in tree order (`curl` last when
    /// it is not one of them).
    names: Vec<String>,
    /// Index into `names`.
    col: usize,
    form: Form,
    verdict: Verdict,
    /// The name the form last put in the name field.
    prefilled: String,
    /// Why the last `Enter` saved nothing (drawn in the verdict box, in
    /// red, until the next key).
    error: Option<String>,
}

impl CurlImport {
    /// A form over `text`, collection `names[col]`, with `verdict`.
    fn new(text: String, title: String, names: Vec<String>, col: usize, verdict: Verdict) -> Self {
        let prefilled = verdict.default_name();
        let form = Form::new(title, "import")
            .choice("collection", &[""], "")
            .field("name", &prefilled)
            .toggle("replace", false)
            .focused(F_NAME);
        let mut ci = Self {
            text,
            names,
            col,
            form,
            verdict,
            prefilled,
            error: None,
        };
        ci.set_collection_field();
        ci
    }

    /// The chosen collection's name.
    pub(crate) fn collection(&self) -> &str {
        self.names
            .get(self.col)
            .map_or(CURL_COLLECTION, String::as_str)
    }

    /// The verdict (tests).
    #[cfg(test)]
    pub(crate) fn verdict(&self) -> &Verdict {
        &self.verdict
    }

    /// The form (tests).
    #[cfg(test)]
    pub(crate) fn form(&self) -> &Form {
        &self.form
    }

    /// Why the last `Enter` saved nothing (tests).
    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Field 0 as a choice over a window of `names` around the chosen
    /// one, so the chosen one is always drawn.
    fn set_collection_field(&mut self) {
        let width = |i: usize| self.names[i].chars().count() + 2;
        let (mut a, mut b) = (self.col, self.col + 1);
        let mut used = width(self.col);
        loop {
            let mut grew = false;
            if b < self.names.len() && used + width(b) <= CHOICE_WIDTH {
                used += width(b);
                b += 1;
                grew = true;
            }
            if a > 0 && used + width(a - 1) <= CHOICE_WIDTH {
                a -= 1;
                used += width(a);
                grew = true;
            }
            if !grew {
                break;
            }
        }
        let opts: Vec<&str> = self.names[a..b].iter().map(String::as_str).collect();
        let label = if self.names.len() > b - a {
            format!("collection ({}/{})", self.col + 1, self.names.len())
        } else {
            "collection".to_string()
        };
        let one = Form::new("", "").choice(&label, &opts, self.collection());
        if let Some(f) = one.fields.into_iter().next() {
            self.form.fields[F_COLL] = f;
        }
    }

    /// A new verdict: the name follows it unless it was typed into.
    fn set_verdict(&mut self, verdict: Verdict) {
        let edited = self.form.value(F_NAME) != self.prefilled;
        self.verdict = verdict;
        if !edited {
            self.prefilled = self.verdict.default_name();
            self.form.set_value(F_NAME, &self.prefilled);
        }
    }

    /// The name field was typed into.
    fn name_edited(&self) -> bool {
        self.form.value(F_NAME) != self.prefilled
    }

    /// Draw the form, its verdict box under it.
    fn render(&self, frame: &mut Frame, area: Rect) {
        let r0 = self.form.rect(area);
        let inner_w = r0.width.saturating_sub(4).max(10) as usize;
        let colour = match &self.verdict {
            Verdict::Flow(_) => Color::Green,
            Verdict::Request { .. } => Color::Yellow,
            Verdict::Refused(_) => Color::Red,
        };
        let mut lines: Vec<(String, Color)> = wrap(&self.verdict.line(), inner_w)
            .into_iter()
            .take(4)
            .map(|l| (l, colour))
            .collect();
        if let Some(e) = &self.error {
            lines.extend(
                wrap(e, inner_w)
                    .into_iter()
                    .take(3)
                    .map(|l| (l, Color::Red)),
            );
        }
        let vh = (lines.len() as u16 + 2).min(area.height.saturating_sub(r0.height));
        let top = Rect {
            height: area.height.saturating_sub(vh),
            ..area
        };
        let r = self.form.rect(top);
        self.form.render(frame, top);
        if vh < 3 {
            return;
        }
        let vr = Rect {
            x: r.x,
            y: r.y + r.height,
            width: r.width,
            height: vh,
        };
        kludge_tab_api::overlay::clear(frame, vr);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" verdict ")
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(vr);
        frame.render_widget(block, vr);
        let shown: Vec<Line> = lines
            .into_iter()
            .take(inner.height as usize)
            .map(|(l, c)| Line::styled(format!(" {l}"), Style::default().fg(c)))
            .collect();
        frame.render_widget(Paragraph::new(shown), inner);
    }
}

/// `text` in lines of at most `w` characters, broken at spaces (a word
/// longer than `w` is cut).
fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        loop {
            let used = line.chars().count();
            let gap = usize::from(used > 0);
            if used + gap + word.len() <= w {
                if gap == 1 {
                    line.push(' ');
                }
                line.extend(word.iter());
                break;
            }
            if used > 0 {
                out.push(std::mem::take(&mut line));
                continue;
            }
            let rest = word.split_off(w.min(word.len()));
            out.push(word.into_iter().collect());
            word = rest;
            if word.is_empty() {
                break;
            }
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

/// `Authorization (the request's auth sends the token), Content-Type
/// (the request sends it already)`: what a flow left out, and why.
fn left_out(dropped: &[String], request: bool) -> String {
    let is_cred = |d: &&String| {
        import::curl_import::CREDENTIAL_HEADERS
            .iter()
            .chain(&["Cookie"])
            .any(|c| d.eq_ignore_ascii_case(c))
    };
    let creds: Vec<&String> = dropped.iter().filter(is_cred).collect();
    let rest: Vec<&String> = dropped.iter().filter(|d| !is_cred(d)).collect();
    let join = |v: &[&String]| v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
    let mut parts = Vec::new();
    if !creds.is_empty() {
        parts.push(format!(
            "{} ({})",
            join(&creds),
            if request {
                "your presets and profiles supply credentials"
            } else {
                "the request's auth sends the token"
            }
        ));
    }
    if !rest.is_empty() {
        parts.push(format!(
            "{} (the request sends {} already)",
            join(&rest),
            if rest.len() == 1 { "it" } else { "them" }
        ));
    }
    parts.join(", ")
}

/// The flow status's parenthesis, short enough for a 48-character
/// FLOWID at 140 columns: the vars unless the one var is the name
/// itself, what the flow holds, and the credentials left out (the
/// request's own auth sends the token; a header the request sends
/// already is not worth the room).
fn flow_detail(
    name: &str,
    vars: &[(String, String)],
    headers: usize,
    body: bool,
    dropped: &[String],
) -> String {
    let mut parts = Vec::new();
    if !(vars.len() == 1 && vars[0].1 == name) {
        parts.push(vars_text(vars));
    }
    parts.push(crate::entries::what_it_holds(headers, body));
    let creds: Vec<&str> = dropped
        .iter()
        .filter(|d| {
            import::curl_import::CREDENTIAL_HEADERS
                .iter()
                .chain(&["Cookie"])
                .any(|c| d.eq_ignore_ascii_case(c))
        })
        .map(String::as_str)
        .collect();
    if !creds.is_empty() {
        parts.push(format!(
            "left out {}: the request's auth sends the token",
            creds.join(", ")
        ));
    }
    parts.retain(|p| !p.is_empty());
    parts.join("; ")
}

impl HttpTab {
    /// The dry run: what `text` is to collection `coll` with this tab's
    /// HTTP profile.
    fn curl_verdict(&self, text: &str, coll: &str) -> Verdict {
        let opts = CurlImportOpts {
            collection: Some(coll.to_string()),
            profile: Some(self.env_active.clone()),
            ..CurlImportOpts::default()
        };
        match import_curl_matched(&self.kv, text, &opts, true) {
            Ok(CurlDone::Entry(e)) => Verdict::Flow(e),
            Ok(CurlDone::WouldAddRequest {
                collection,
                created_collection,
                near,
            }) => Verdict::Request {
                collection,
                created: created_collection,
                name: import::curl_request(text)
                    .map(|r| r.name)
                    .unwrap_or_default(),
                near,
            },
            // A dry run saves nothing, so it never answers `Request`.
            Ok(CurlDone::Request(r)) => Verdict::Request {
                collection: r.collection,
                created: r.created_collection,
                name: r.name,
                near: r.near,
            },
            Err(e) => Verdict::Refused(tab_words(e.message())),
        }
    }

    /// Open the curl import form over `text` (a curl command, already
    /// read: never the clipboard here). `fallback` is the collection to
    /// start on when the curl is no flow of any (the open request's, the
    /// cursor's).
    pub(crate) fn open_curl_import(&mut self, text: &str, fallback: Option<String>) {
        let text = text.trim().to_string();
        let req = match import::curl_import::curl_request_kept(&text) {
            Ok((r, _)) => r,
            Err(why) => {
                self.set_status(format!("import curl: {why}"), StatusKind::Error);
                return;
            }
        };
        let mut names: Vec<String> = self.collections.iter().map(|c| c.name.clone()).collect();
        if !names.iter().any(|n| n == CURL_COLLECTION) {
            names.push(CURL_COLLECTION.to_string());
        }
        // The first collection (tree order) the curl is a flow of: only
        // those with a request of the curl's method are asked.
        let mut start = None;
        for (i, c) in self.collections.iter().enumerate() {
            if !c
                .requests
                .iter()
                .any(|r| r.method.eq_ignore_ascii_case(&req.method))
            {
                continue;
            }
            if let v @ Verdict::Flow(_) = self.curl_verdict(&text, &c.name) {
                start = Some((names.iter().position(|n| *n == c.name).unwrap_or(i), v));
                break;
            }
        }
        let (col, verdict) = match start {
            Some(s) => s,
            None => {
                let col = fallback
                    .and_then(|f| names.iter().position(|n| *n == f))
                    .or_else(|| names.iter().position(|n| n == CURL_COLLECTION))
                    .unwrap_or(0);
                let v = self.curl_verdict(&text, &names[col]);
                (col, v)
            }
        };
        let title = format!("import curl: {}", short_form(&req.method, &req.url));
        self.popup = Some(Popup::CurlImport(Box::new(CurlImport::new(
            text, title, names, col, verdict,
        ))));
    }

    /// A key while the form is open.
    pub(crate) fn curl_import_key(&mut self, key: KeyEvent) {
        let Some(Popup::CurlImport(mut ci)) = self.popup.take() else {
            return;
        };
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if ci.form.focus == F_COLL
            && plain
            && matches!(
                key.code,
                KeyCode::Char('t') | KeyCode::Right | KeyCode::Left
            )
        {
            let n = ci.names.len().max(1);
            ci.col = if key.code == KeyCode::Left {
                (ci.col + n - 1) % n
            } else {
                (ci.col + 1) % n
            };
            ci.set_collection_field();
            let v = self.curl_verdict(&ci.text, ci.collection());
            ci.set_verdict(v);
            ci.form.status = None;
            ci.error = None;
            self.popup = Some(Popup::CurlImport(ci));
            return;
        }
        ci.error = None;
        match ci.form.handle_key(&key) {
            FormOutcome::Continue => self.popup = Some(Popup::CurlImport(ci)),
            FormOutcome::Cancel => {}
            FormOutcome::Submit => match self.submit_curl_import(&ci) {
                Ok(()) => {}
                Err(why) => {
                    ci.form.set_status("not saved - why is under the verdict");
                    ci.error = Some(why);
                    self.popup = Some(Popup::CurlImport(ci));
                }
            },
        }
    }

    /// A paste while the form is open: into the focused field.
    pub(crate) fn curl_import_paste(&mut self, text: &str) {
        if let Some(Popup::CurlImport(ci)) = self.popup.as_mut() {
            ci.form.paste(text);
        }
    }

    /// Draw the form.
    pub(crate) fn render_curl_import(&self, frame: &mut Frame, area: Rect, ci: &CurlImport) {
        ci.render(frame, area);
    }

    /// `Enter`: save the flow (or the new request). An error keeps the
    /// form open with the reason.
    fn submit_curl_import(&mut self, ci: &CurlImport) -> Result<(), String> {
        let coll = ci.collection().to_string();
        let name = ci.form.value(F_NAME).trim().to_string();
        let replace = ci.form.is_on(F_REPLACE);
        let mut opts = CurlImportOpts {
            collection: Some(coll.clone()),
            profile: Some(self.env_active.clone()),
            replace,
            ..CurlImportOpts::default()
        };
        match &ci.verdict {
            Verdict::Refused(why) => return Err(why.clone()),
            Verdict::Flow(e) => {
                if name.is_empty() {
                    return Err("a flow name first".into());
                }
                let name =
                    crate::entries::check_name(&name).map_err(|why| format!("name: {why}"))?;
                if !replace && let Some(old) = crate::entries::find(&*self.kv, &e.collection, &name)
                {
                    return Err(format!(
                        "entry {} exists in {} - another name, or turn on replace",
                        old.name, e.collection
                    ));
                }
                opts.entry = Some(name);
            }
            Verdict::Request { collection, .. } => {
                if name.is_empty() {
                    return Err("a name first".into());
                }
                if ci.name_edited() {
                    if !replace
                        && let Some(c) = crate::load_collections(&*self.kv)
                            .into_iter()
                            .find(|c| c.name.eq_ignore_ascii_case(collection))
                        && let Some(r) = c
                            .requests
                            .iter()
                            .find(|r| r.folder.is_empty() && r.name.eq_ignore_ascii_case(&name))
                    {
                        return Err(format!(
                            "request {} exists in {} - another name, or turn on replace",
                            r.name, c.name
                        ));
                    }
                    opts.name = Some(name);
                }
            }
        }
        let done = import_curl_matched(&self.kv, &ci.text, &opts, false)
            .map_err(|e| tab_words(e.message()))?;
        self.tree.writes += 1;
        self.refresh_collections();
        self.tree.generation = import::collections_generation();
        match done {
            CurlDone::Entry(e) => {
                let name = e.entry.as_deref().unwrap_or_default();
                let msg = format!(
                    "flow {name} saved to {} - n on the request runs it ({})",
                    e.matched,
                    flow_detail(name, &e.vars, e.headers.len(), e.body, &e.dropped)
                );
                if let Some((col, req)) = self.find_request_path(&e.matched) {
                    self.select_req(col, req);
                }
                self.set_status(msg, StatusKind::Info);
            }
            CurlDone::Request(r) => {
                let mut msg = format!("new request {}", r.path);
                if r.created_collection {
                    msg.push_str(" (a new collection)");
                }
                if !r.dropped.is_empty() {
                    msg.push_str(&format!("; left out {}", left_out(&r.dropped, true)));
                }
                if let Some((col, req)) = self.find_request_path(&r.path) {
                    self.select_req(col, req);
                    self.open_request_tab(col, req);
                }
                self.set_status(msg, StatusKind::Info);
            }
            CurlDone::WouldAddRequest { .. } => {}
        }
        Ok(())
    }

    /// `collection/folder/name` to `(col, req)` in this tab.
    fn find_request_path(&self, path: &str) -> Option<(usize, usize)> {
        self.collections.iter().enumerate().find_map(|(ci, c)| {
            let rest = path.strip_prefix(&c.name)?.strip_prefix('/')?;
            c.requests
                .iter()
                .position(|r| crate::headless::request_rel(r) == rest)
                .map(|ri| (ci, ri))
        })
    }

    /// The form on a sample (the glyph guard): `form` = a flow verdict
    /// over this tab's first collection (no store read or write), `picker`
    /// = the sidebar's `I` picker with a curl on the clipboard, `close`
    /// closes either. A sample secret var is masked on screen.
    #[doc(hidden)]
    pub fn show_curl_import_sample(&mut self, which: &str) {
        self.popup = None;
        let text = "curl -X POST https://api.example.invalid/executeFlow/1234 -H 'Authorization: Bearer sample-secret' -d '{\"mode\":\"nightly\"}'";
        match which {
            "picker" => self.open_import_picker(Some(text.to_string())),
            "form" => {
                let coll = self
                    .collections
                    .first()
                    .map_or_else(|| "guard".to_string(), |c| c.name.clone());
                let mut names: Vec<String> =
                    self.collections.iter().map(|c| c.name.clone()).collect();
                if names.is_empty() {
                    names.push(coll.clone());
                }
                if !names.iter().any(|n| n == CURL_COLLECTION) {
                    names.push(CURL_COLLECTION.to_string());
                }
                let col = names.iter().position(|n| *n == coll).unwrap_or(0);
                let verdict = Verdict::Flow(EntryImported {
                    collection: coll.clone(),
                    matched: format!("{coll}/executeFlow"),
                    entry: Some("1234".into()),
                    vars: vec![
                        ("FLOW_ID".into(), "1234".into()),
                        ("API_TOKEN".into(), "sample-secret".into()),
                    ],
                    headers: vec!["X-Tenant".into()],
                    dropped: vec!["Authorization".into()],
                    body: true,
                    created: false,
                    updated: false,
                });
                let title = "import curl: POST api.example.invalid/executeFlow/1234".to_string();
                self.popup = Some(Popup::CurlImport(Box::new(CurlImport::new(
                    text.to_string(),
                    title,
                    names,
                    col,
                    verdict,
                ))));
            }
            _ => {}
        }
    }
}

/// The CLI's flag words in a refusal, said the tab's way.
fn tab_words(msg: &str) -> String {
    msg.replace(
        " - pass --name to import it as a request",
        " - import it with kludge http import --curl - --name <name>",
    )
    .replace("--entry: ", "name: ")
    .replace(" - name it with --entry", " - type a name")
    .replace(
        "(--replace overwrites)",
        "- another name, or turn on replace",
    )
    .replace(
        "(--replace overwrites it)",
        "- another name, or turn on replace",
    )
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_short_form_drops_scheme_user_query_and_cuts() {
        assert_eq!(
            short_form(
                "POST",
                "http://localhost:8002/api/v1/executeFlow/aaaa1111bbbb2222"
            ),
            "POST localhost:8002/api/v1/executeFlow/aaa..."
        );
        assert_eq!(
            short_form("GET", "https://u:p@h.test/x?token=s3cret#f"),
            "GET h.test/x"
        );
    }

    #[test]
    fn wrap_breaks_at_spaces_and_cuts_long_words() {
        assert_eq!(wrap("ab cd ef", 5), ["ab cd", "ef"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("", 3), [""]);
    }

    #[test]
    fn the_flow_status_names_vars_only_when_they_are_not_the_name() {
        let v = |k: &str, x: &str| vec![(k.to_string(), x.to_string())];
        let auth = vec!["Authorization".to_string(), "Content-Type".to_string()];
        assert_eq!(
            flow_detail("abc", &v("FLOWID", "abc"), 0, true, &auth),
            "body; left out Authorization: the request's auth sends the token"
        );
        assert_eq!(
            flow_detail("nightly", &v("FLOWID", "abc"), 2, true, &[]),
            "FLOWID=abc; 2 headers, body"
        );
    }

    #[test]
    fn left_out_says_why() {
        let d = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            left_out(&d(&["Authorization"]), false),
            "Authorization (the request's auth sends the token)"
        );
        assert_eq!(
            left_out(&d(&["Authorization", "Content-Type"]), false),
            "Authorization (the request's auth sends the token), Content-Type (the request sends it already)"
        );
    }
}
