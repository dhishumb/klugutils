//! `kludge http hurl`: requests as a [hurl](https://hurl.dev) file. Each
//! entry is written from the request's send job (`HttpTab::job_for`: the
//! inherited headers and auth, path params filled, its scripts and
//! checks), with `{{KEY}}` kept - hurl's template syntax is kludge's - so
//! the file is reusable and holds no profile value.
//!
//! - **Auth** becomes a header over a variable: a token preset, OAuth 2.0
//!   or a literal Bearer token is `Authorization: Bearer {{kludge_token}}`
//!   (one variable per distinct token source: `kludge_token`,
//!   `kludge_token_2`, ...); Basic is `[BasicAuth]`; an API key a header or
//!   a query param. A credential that is already `{{KEY}}` stays; a literal
//!   one (a Basic password, an API key, a header or query value whose name
//!   looks secret) becomes `{{kludge_password}}` / `{{kludge_api_key}}` /
//!   `{{kludge_secret}}`. Digest, NTLM and SigV4 have no form here: a `#`
//!   comment and one warning.
//! - **Checks** (`asserts::to_hurl`): `status`, `duration`, `header`,
//!   `jsonpath` and `body` where hurl's assert means the same; anything
//!   else is a comment and a warning each. `vars:post-response` paths are
//!   `[Captures]`.
//! - **Scripts** (pre-request, post-response, tests - the collection's and
//!   folders' too): a comment per script, one warning per request.
//! - `{{$uuid}}` (and `$guid` / `$randomUUID`) becomes hurl's
//!   `{{newUuid}}`; any other `{{$...}}` is warned about.
//!
//! [`write`] also lists every variable the file reads and how `kludge http
//! hurl --run` fills it ([`Fill`]): the headless side resolves them into
//! a 0600 variables file, never argv.
//!
//! [`write_blocks`] is the same entry writer for `kludge http export
//! --format hurl` (`hurl_safe.rs`): jobs built from the safe copy, every
//! credential written as the copy's `{{NAME}}` (no `kludge_*` variable),
//! each block's own variables in its `[Options]`.

use std::collections::{BTreeMap, BTreeSet};

use kludge_storage::is_secret_key;

use crate::{ApiKeyLocation, AuthKind, BodyKind, SendJob, asserts};

/// How `--run` fills a variable the file reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fill {
    /// `{{KEY}}`: the request's own map (profile, collection, folders,
    /// request vars).
    Var,
    /// The bearer token the request's auth produces (`kludge http token`).
    Token,
    /// A credential the request holds as text, resolved over its map.
    Secret(String),
}

/// A variable the file reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NeededVar {
    pub name: String,
    /// The entry (index into the requests written) whose job fills it.
    pub entry: usize,
    pub fill: Fill,
}

/// A written file.
#[derive(Clone, Debug, Default)]
pub(crate) struct Hurl {
    pub text: String,
    /// One line per thing without a hurl form (for stderr).
    pub warnings: Vec<String>,
    /// Every variable the file reads, in first-use order (not captures,
    /// not hurl's own `newUuid`).
    pub vars: Vec<NeededVar>,
}

/// Hurl's own functions, never filled.
const HURL_FUNCTIONS: [&str; 2] = ["newUuid", "newDate"];

/// kludge's dynamic variables hurl has a function for.
const UUID_VARS: [&str; 3] = ["$uuid", "$guid", "$randomUUID"];

/// The requests `(path, job)` as one hurl file; `title` (the target as
/// given) heads it.
pub(crate) fn write(title: &str, entries: &[(String, SendJob)]) -> Hurl {
    let mut w = Writer::default();
    let mut body = String::new();
    for (i, (path, job)) in entries.iter().enumerate() {
        let text = w.entry(i, path, job, &[]);
        let text = w.templates(i, path, &text);
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&text);
        // Captures are there for the entries after this one.
        let caps = std::mem::take(&mut w.entry_captures);
        w.captures.extend(caps);
    }
    let mut head = format!("# kludge http hurl {title}\n");
    if !w.vars.is_empty() {
        let names: Vec<&str> = w.vars.iter().map(|v| v.name.as_str()).collect();
        head.push_str(&format!("# variables: {}\n", names.join(", ")));
        for (name, about) in &w.about {
            head.push_str(&format!("#   {name}: {about}\n"));
        }
        head.push_str(&format!(
            "# run with them: kludge http hurl {title} --run\n"
        ));
    }
    Hurl {
        text: format!("{head}\n{body}"),
        warnings: w.warnings,
        vars: w.vars,
    }
}

/// The status line's tail for `warnings`: `""`, or `, N warning(s): <the
/// first>` (the tab's `X` export and `yC` copy).
pub(crate) fn warning_note(warnings: &[String]) -> String {
    match warnings {
        [] => String::new(),
        [one] => format!(", 1 warning: {one}"),
        [first, ..] => format!(", {} warnings: {first}", warnings.len()),
    }
}

/// One block of `kludge http export --format hurl` (8.1, `hurl_safe.rs`):
/// a request (or a request with an entry applied) of the safe copy, its
/// send job, and the variables its `[Options]` defines.
pub(crate) struct Block {
    pub title: String,
    pub job: SendJob,
    /// `(name, value)`: `variable: name=value` lines in its `[Options]`.
    pub options: Vec<(String, String)>,
}

/// [`write_blocks`]'s result: the blocks' text and what they read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Written {
    pub body: String,
    /// Every variable read from outside the file, in first-use order (not
    /// a capture, not a block's own `[Options]` variable, not hurl's
    /// functions).
    pub reads: Vec<String>,
    /// The `[Captures]` names.
    pub captures: BTreeSet<String>,
    pub warnings: Vec<String>,
}

/// `blocks` written from the safe copy (`export::safe`): every credential
/// is already a `{{NAME}}` there and is written as it is - no
/// `kludge_token` / `kludge_password` / `kludge_api_key` /
/// `kludge_secret` variable - and each block's options go in its
/// `[Options]` as `variable: K=V`.
pub(crate) fn write_blocks(blocks: &[Block]) -> Written {
    let mut w = Writer {
        safe: true,
        ..Writer::default()
    };
    let mut body = String::new();
    for (i, b) in blocks.iter().enumerate() {
        let opts: Vec<String> = b
            .options
            .iter()
            .map(|(k, v)| format!("variable: {k}={}", variable_value(v)))
            .collect();
        w.local = b.options.iter().map(|(k, _)| k.clone()).collect();
        let text = w.entry(i, &b.title, &b.job, &opts);
        let text = w.templates(i, &b.title, &text);
        w.local.clear();
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&text);
        let caps = std::mem::take(&mut w.entry_captures);
        w.captures.extend(caps);
    }
    Written {
        body,
        reads: w.vars.into_iter().map(|v| v.name).collect(),
        captures: w.captures,
        warnings: w.warnings,
    }
}

/// A `variable:` option's value: bare when hurl reads it back as the same
/// text (a name-like word, or an integer without a leading zero), else a
/// quoted string (`007`, `12.50`, `true`, a space would not survive bare).
pub(crate) fn variable_value(v: &str) -> String {
    let word = v
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !["true", "false", "null"].contains(&v);
    let integer = !v.is_empty()
        && v.len() <= 18
        && v.chars().all(|c| c.is_ascii_digit())
        && (v == "0" || !v.starts_with('0'));
    if word || integer {
        v.to_string()
    } else {
        quote(v)
    }
}

#[derive(Default)]
struct Writer {
    /// Written from the safe copy: credentials as they are, no `kludge_*`
    /// variable (`write_blocks`).
    safe: bool,
    /// The block's own `[Options]` variables: read, but not from outside.
    local: BTreeSet<String>,
    warnings: Vec<String>,
    vars: Vec<NeededVar>,
    /// `(source key, variable)`: one token / credential variable per
    /// distinct source.
    slots: Vec<(String, String)>,
    /// How many of each base name were handed out.
    taken: BTreeMap<String, usize>,
    /// `(variable, where it comes from)` for the file's head.
    about: Vec<(String, String)>,
    /// Captured by earlier entries.
    captures: BTreeSet<String>,
    /// Captured by the entry being written.
    entry_captures: Vec<String>,
    /// `{{$x}}` already warned about.
    dynamic_warned: BTreeSet<String>,
}

impl Writer {
    /// The variable for `source` (a new `base`, `base_2`, ... the first
    /// time), filled by entry `entry` with `fill`.
    fn slot(
        &mut self,
        base: &str,
        source: String,
        entry: usize,
        fill: Fill,
        about: String,
    ) -> String {
        let key = format!("{base}\n{source}");
        if let Some((_, n)) = self.slots.iter().find(|(k, _)| *k == key) {
            return n.clone();
        }
        let n = self.taken.entry(base.to_string()).or_default();
        *n += 1;
        let name = if *n == 1 {
            base.to_string()
        } else {
            format!("{base}_{n}")
        };
        self.slots.push((key, name.clone()));
        self.vars.push(NeededVar {
            name: name.clone(),
            entry,
            fill,
        });
        self.about.push((name.clone(), about));
        name
    }

    /// A credential as written: empty or already `{{KEY}}` as is, else a
    /// variable over it.
    fn credential(&mut self, base: &str, raw: &str, entry: usize, about: String) -> String {
        let t = raw.trim();
        // The safe copy holds no literal credential: `{{NAME}}`s only.
        if t.is_empty() || is_variable(t) || self.safe {
            return t.to_string();
        }
        let name = self.slot(
            base,
            t.to_string(),
            entry,
            Fill::Secret(t.to_string()),
            about,
        );
        format!("{{{{{name}}}}}")
    }

    /// The token variable for entry `entry` (`key` names its source).
    fn token(&mut self, key: String, entry: usize, path: &str) -> String {
        let name = self.slot(
            "kludge_token",
            key,
            entry,
            Fill::Token,
            format!("kludge http token {path}"),
        );
        format!("{{{{{name}}}}}")
    }

    /// Entry `i`: `# path`, the comments for what has no form, the
    /// request, then the response's captures and asserts.
    fn entry(&mut self, i: usize, path: &str, job: &SendJob, options: &[String]) -> String {
        let s = &job.state;
        let mut out = format!("# {path}\n");
        if s.method.eq_ignore_ascii_case("WS") {
            out.push_str("# a WebSocket request: not exported (hurl speaks HTTP)\n");
            self.warnings
                .push(format!("{path}: a WebSocket request, left out"));
            return out;
        }
        let mut notes: Vec<String> = Vec::new();
        let scripts: Vec<_> = job.pre.iter().chain(job.post.iter()).collect();
        for seg in &scripts {
            notes.push(format!(
                "{} script ({}) not exported: hurl runs no scripts",
                seg.label,
                seg.lang.label()
            ));
        }
        if !scripts.is_empty() {
            self.warnings.push(format!(
                "{path}: {} script(s) exported as comments (hurl runs no scripts)",
                scripts.len()
            ));
        }

        // Auth.
        let a = &s.auth;
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut query: Vec<(String, String)> = Vec::new();
        let mut api_query: Option<(String, String)> = None;
        let mut basic: Option<(String, String)> = None;
        if job.preset.is_some() {
            let v = if self.safe {
                // The safe copy turns a preset into a Bearer `{{P_TOKEN}}`;
                // one that got here anyway reads the same name.
                format!(
                    "{{{{{}_TOKEN}}}}",
                    super::safe::upper_snake(a.preset.trim())
                )
            } else {
                self.token(
                    format!("preset:{}", a.preset.trim().to_ascii_uppercase()),
                    i,
                    path,
                )
            };
            headers.push(("Authorization".into(), format!("Bearer {v}")));
        } else {
            match a.kind {
                AuthKind::Bearer if !a.bearer_token.trim().is_empty() => {
                    let t = a.bearer_token.trim();
                    let v = if is_variable(t) || self.safe {
                        t.to_string()
                    } else {
                        self.token(format!("bearer:{t}"), i, path)
                    };
                    headers.push(("Authorization".into(), format!("Bearer {v}")));
                }
                AuthKind::OAuth2 if self.safe => {
                    headers.push(("Authorization".into(), "Bearer {{KLUDGE_TOKEN}}".into()));
                }
                AuthKind::OAuth2 => {
                    let o = &a.oauth;
                    let key = format!(
                        "oauth:{}|{}|{:?}|{}|{}|{}",
                        o.token_url, o.client_id, o.grant, o.scope, o.username, o.access_token
                    );
                    let v = self.token(key, i, path);
                    headers.push(("Authorization".into(), format!("Bearer {v}")));
                }
                AuthKind::Basic => {
                    let pass = self.credential(
                        "kludge_password",
                        &a.basic_password,
                        i,
                        format!("the Basic password of {path}"),
                    );
                    basic = Some((a.basic_username.trim().to_string(), pass));
                }
                AuthKind::ApiKey if !a.api_key_name.trim().is_empty() => {
                    let v = self.credential(
                        "kludge_api_key",
                        &a.api_key_value,
                        i,
                        format!("the API key of {path}"),
                    );
                    let pair = (a.api_key_name.trim().to_string(), v);
                    match a.api_key_in {
                        ApiKeyLocation::Header => headers.push(pair),
                        ApiKeyLocation::Query => api_query = Some(pair),
                    }
                }
                AuthKind::Digest | AuthKind::Ntlm | AuthKind::AwsV4 => {
                    notes.push(format!(
                        "auth: {} - no hurl form here; add it by hand",
                        a.kind.label()
                    ));
                    self.warnings.push(format!(
                        "{path}: {} auth exported as a comment (no hurl form here)",
                        a.kind.label()
                    ));
                }
                _ => {}
            }
        }
        for h in s.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
            let v = if is_secret_key(&h.key) {
                self.credential(
                    "kludge_secret",
                    &h.value,
                    i,
                    format!("the {} header of {path}", h.key),
                )
            } else {
                h.value.clone()
            };
            headers.push((h.key.clone(), v));
        }
        let has_ct = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        match s.body_kind {
            BodyKind::Json | BodyKind::GraphQL if !has_ct => {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            BodyKind::Raw if !has_ct && !s.body_content_type.trim().is_empty() => {
                headers.push((
                    "Content-Type".into(),
                    s.body_content_type.trim().to_string(),
                ));
            }
            _ => {}
        }
        for p in s.params.iter().filter(|p| p.enabled && !p.key.is_empty()) {
            let v = if is_secret_key(&p.key) {
                self.credential(
                    "kludge_secret",
                    &p.value,
                    i,
                    format!("the {} query value of {path}", p.key),
                )
            } else {
                p.value.clone()
            };
            query.push((p.key.clone(), v));
        }
        query.extend(api_query);

        // The response: captures and asserts.
        let mut captures: Vec<String> = Vec::new();
        for (name, expr) in &job.vars_post {
            match asserts::hurl_query(expr) {
                Some(q) => {
                    captures.push(format!("{}: {q}", key(name)));
                    self.entry_captures.push(name.clone());
                }
                None => {
                    notes.push(format!(
                        "vars:post-response {name}: {expr} - no hurl capture for it"
                    ));
                    self.warnings.push(format!(
                        "{path}: vars:post-response `{name}` exported as a comment (no hurl capture for it)"
                    ));
                }
            }
        }
        let mut checks: Vec<String> = Vec::new();
        for line in asserts::lines(&job.checks) {
            match asserts::to_hurl(line) {
                Some(h) => checks.push(h),
                None => {
                    notes.push(format!("check: {line} - no hurl assert for it"));
                    self.warnings.push(format!(
                        "{path}: check `{line}` exported as a comment (no hurl assert for it)"
                    ));
                }
            }
        }

        for n in &notes {
            out.push_str(&format!("# {n}\n"));
        }
        let method = if s.body_kind == BodyKind::GraphQL {
            "POST".to_string()
        } else {
            s.method.trim().to_ascii_uppercase()
        };
        out.push_str(&format!("{method} {}\n", value(s.url.trim())));
        for (k, v) in &headers {
            out.push_str(&format!("{}: {}\n", key(k), value(v)));
        }
        if job.conn.follow_redirects || !options.is_empty() {
            out.push_str("[Options]\n");
            if job.conn.follow_redirects {
                out.push_str("location: true\n");
            }
            for o in options {
                out.push_str(o);
                out.push('\n');
            }
        }
        if !query.is_empty() {
            out.push_str("[QueryStringParams]\n");
            for (k, v) in &query {
                out.push_str(&format!("{}: {}\n", key(k), value(v)));
            }
        }
        if let Some((user, pass)) = &basic {
            out.push_str(&format!("[BasicAuth]\n{}: {}\n", key(user), value(pass)));
        }
        self.body(path, job, &mut out);
        if !captures.is_empty() || !checks.is_empty() {
            out.push_str("\nHTTP *\n");
            if !captures.is_empty() {
                out.push_str("[Captures]\n");
                for c in &captures {
                    out.push_str(c);
                    out.push('\n');
                }
            }
            if !checks.is_empty() {
                out.push_str("[Asserts]\n");
                for c in &checks {
                    out.push_str(c);
                    out.push('\n');
                }
            }
        }
        out
    }

    /// The body: a JSON body as it is (when it parses), a form's
    /// `[FormParams]`, a multipart's `[MultipartFormData]`, GraphQL as a
    /// `graphql` block, anything else a text string.
    fn body(&mut self, path: &str, job: &SendJob, out: &mut String) {
        let s = &job.state;
        match s.body_kind {
            BodyKind::None => {}
            BodyKind::Json => {
                let t = s.body.trim();
                if t.is_empty() {
                    return;
                }
                let native = (t.starts_with('{') || t.starts_with('['))
                    && serde_json::from_str::<serde::de::IgnoredAny>(t).is_ok();
                if native {
                    out.push_str(t);
                    out.push('\n');
                } else {
                    self.text_body(path, t, out);
                }
            }
            BodyKind::Raw => {
                if !s.body.is_empty() {
                    self.text_body(path, &s.body, out);
                }
            }
            BodyKind::GraphQL => {
                let q = s.body.trim();
                if q.contains("```") {
                    self.warnings
                        .push(format!("{path}: a GraphQL query holding ``` - left out"));
                    out.push_str("# GraphQL query left out: it holds ```\n");
                    return;
                }
                out.push_str("```graphql\n");
                out.push_str(q);
                out.push('\n');
                let vars = s.body_variables.trim();
                if !vars.is_empty() && vars != "{}" {
                    out.push_str("\nvariables ");
                    out.push_str(vars);
                    out.push('\n');
                }
                out.push_str("```\n");
            }
            BodyKind::Form => {
                let rows: Vec<_> = s
                    .body_form
                    .iter()
                    .filter(|p| p.enabled && !p.key.is_empty())
                    .collect();
                if !rows.is_empty() {
                    out.push_str("[FormParams]\n");
                    for p in rows {
                        out.push_str(&format!("{}: {}\n", key(&p.key), value(&p.value)));
                    }
                }
            }
            BodyKind::Multipart => {
                let rows: Vec<_> = s
                    .body_multipart
                    .iter()
                    .filter(|r| r.enabled && !r.name.is_empty())
                    .collect();
                if !rows.is_empty() {
                    out.push_str("[MultipartFormData]\n");
                    for r in rows {
                        if r.is_file {
                            let ct = r.content_type.trim();
                            let ct = if ct.is_empty() {
                                String::new()
                            } else {
                                format!(" {ct}")
                            };
                            out.push_str(&format!(
                                "{}: file,{};{ct}\n",
                                key(&r.name),
                                value(r.value.trim())
                            ));
                        } else {
                            out.push_str(&format!("{}: {}\n", key(&r.name), value(&r.value)));
                        }
                    }
                }
            }
        }
    }

    /// A text body: a one-line string when it is one plain line, else a
    /// multiline string (base64 when it holds ```).
    fn text_body(&mut self, path: &str, t: &str, out: &mut String) {
        if !t.contains(['\n', '\r', '`', '\\']) {
            out.push_str(&format!("`{t}`\n"));
        } else if !t.contains("```") {
            out.push_str("```\n");
            out.push_str(t);
            if !t.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("```\n");
        } else {
            use base64::{Engine, engine::general_purpose::STANDARD as B64};
            self.warnings.push(format!(
                "{path}: the body holds ``` - written as base64 (its {{{{KEY}}}}s are not filled)"
            ));
            out.push_str(&format!("base64,{};\n", B64.encode(t)));
        }
    }

    /// Entry `i`'s text with kludge's `{{$uuid}}` as hurl's `{{newUuid}}`,
    /// and every variable it reads recorded.
    fn templates(&mut self, i: usize, path: &str, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            let Some(close) = rest[open + 2..].find("}}") else {
                break;
            };
            let inner = &rest[open + 2..open + 2 + close];
            let name = inner.trim();
            out.push_str(&rest[..open]);
            rest = &rest[open + 2 + close + 2..];
            // A `#` line is a comment: nothing in it is read.
            let in_comment = out
                .rsplit('\n')
                .next()
                .is_some_and(|l| l.trim_start().starts_with('#'));
            if !in_comment && UUID_VARS.contains(&name) {
                out.push_str("{{newUuid}}");
                continue;
            }
            out.push_str("{{");
            out.push_str(inner);
            out.push_str("}}");
            if in_comment
                || HURL_FUNCTIONS.contains(&name)
                || self.captures.contains(name)
                || self.local.contains(name)
            {
                continue;
            }
            if name.starts_with('$') {
                if self.dynamic_warned.insert(name.to_string()) {
                    self.warnings.push(format!(
                        "{path}: {{{{{name}}}}} is a kludge dynamic variable hurl has no form for"
                    ));
                }
                continue;
            }
            if self.vars.iter().any(|v| v.name == name) {
                continue;
            }
            if !hurl_name(name) {
                self.warnings.push(format!(
                    "{path}: {{{{{name}}}}} is not a name hurl accepts (letters, digits, _ and -)"
                ));
            }
            self.vars.push(NeededVar {
                name: name.to_string(),
                entry: i,
                fill: Fill::Var,
            });
        }
        out.push_str(rest);
        out
    }
}

/// `{{KEY}}` alone: already a variable.
fn is_variable(t: &str) -> bool {
    t.len() > 4
        && t.starts_with("{{")
        && t.ends_with("}}")
        && !t[2..t.len() - 2].contains(['{', '}'])
}

/// A name hurl's templates accept.
fn hurl_name(n: &str) -> bool {
    let mut c = n.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || x == '_' || x == '-')
}

/// A key (a header, param or form name): bare when hurl reads it so,
/// else quoted.
fn key(k: &str) -> String {
    let mut bare = String::new();
    let mut rest = k;
    while let Some(open) = rest.find("{{") {
        match rest[open..].find("}}") {
            Some(close) => {
                bare.push_str(&rest[..open]);
                rest = &rest[open + close + 2..];
            }
            None => break,
        }
    }
    bare.push_str(rest);
    let plain = !k.is_empty()
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.[]@$".contains(c));
    if plain { k.to_string() } else { quote(k) }
}

/// A value to the end of the line: `#` and `\` escaped.
fn value(v: &str) -> String {
    v.replace('\\', "\\\\").replace('#', "\\#")
}

/// A hurl quoted string.
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A number as hurl writes it: an integer when it is whole.
pub(crate) fn number(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

/// `name=value` lines for hurl's `--variables-file`; `Err` names a value
/// that cannot be one line.
pub(crate) fn variables_file(vars: &[(String, String)]) -> Result<String, String> {
    let mut out = String::new();
    for (k, v) in vars {
        if v.contains(['\n', '\r']) {
            return Err(format!(
                "variable {k}: its value spans lines (a hurl variables file holds one line each)"
            ));
        }
        out.push_str(&format!("{k}={v}\n"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kludge_storage::{EnvStore, KvStore, Section};

    use super::*;
    use crate::headless::{ExportFormat, HeadlessReq, export_headless};
    use crate::test_support::{MemKv, net_rt};

    /// The golden file: `api/users/create` of [`store`].
    const GOLDEN: &str = include_str!("../../tests/fixtures/hurl/users-create.hurl");

    /// The profile `dev`'s secret values (the exported text holds none).
    const SECRETS: [&str; 3] = ["k-very-secret-1", "cs-hidden-1", "pw-in-profile-1"];

    /// Profile `dev` (`BASE`, secrets `API_KEY` / `DB_PASSWORD`, the `JWT`
    /// token preset at `BASE/token`) and collection `api`:
    /// `users/create` (a JSON body, the `JWT` preset, a header, three
    /// checks), `misc/scripted` (a pre-request script), `misc/signed`
    /// (SigV4), `misc/basic` (Basic with a literal password and a capture).
    pub(crate) fn store(base: &str) -> Arc<dyn KvStore> {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let envs = EnvStore::new(kv.clone());
        envs.seed_defaults().unwrap();
        let mut dev = envs.load("dev").unwrap().unwrap();
        for (k, v) in [
            ("BASE", base.to_string()),
            ("NAME", "zebra".to_string()),
            ("API_KEY", SECRETS[0].to_string()),
            ("JWT_OAUTH_URL", format!("{base}/token")),
            ("JWT_OAUTH_CLIENT_ID", "client-1".to_string()),
            ("JWT_OAUTH_CLIENT_SECRET", SECRETS[1].to_string()),
            ("DB_PASSWORD", SECRETS[2].to_string()),
        ] {
            dev.set(Section::Http, k, &v);
        }
        envs.save(&dev).unwrap();
        let mut c = crate::Collection {
            name: "api".into(),
            folders: vec!["users".into(), "misc".into()],
            ..crate::Collection::default()
        };
        let mut create = crate::import::blank_request("create", "POST");
        create.folder = "users".into();
        create.url = "{{BASE}}/users".into();
        create.body_kind = BodyKind::Json;
        create.body = "{\n  \"name\": \"{{NAME}}\",\n  \"admin\": false\n}".into();
        create.auth.preset = "JWT".into();
        create
            .headers
            .push(crate::curl::header("X-Trace", "kludge"));
        create.asserts =
            "status == 201\nbody.user.name == \"zebra\"\nheaders.content-type contains json\n"
                .into();
        let mut scripted = crate::import::blank_request("scripted", "GET");
        scripted.folder = "misc".into();
        scripted.url = "{{BASE}}/ping".into();
        scripted.pre_script = "bru.setVar('a', 1);".into();
        let mut signed = crate::import::blank_request("signed", "GET");
        signed.folder = "misc".into();
        signed.url = "{{BASE}}/signed".into();
        signed.auth.kind = AuthKind::AwsV4;
        signed.auth.aws_access_key_id = "AKIDEXAMPLE".into();
        signed.auth.aws_secret_access_key = "aws-secret-literal".into();
        let mut basic = crate::import::blank_request("basic", "GET");
        basic.folder = "misc".into();
        basic.url = "{{BASE}}/basic".into();
        basic.auth.kind = AuthKind::Basic;
        basic.auth.basic_username = "ada".into();
        basic.auth.basic_password = "hunter2-literal".into();
        basic.vars_post.push(crate::KvPair {
            key: "user_id".into(),
            value: "res.body.id".into(),
            enabled: true,
            secret: false,
        });
        c.requests = vec![create, scripted, signed, basic];
        crate::import::save_row(&*kv, &c).unwrap();
        kv
    }

    fn req() -> HeadlessReq {
        HeadlessReq {
            profile: "dev".into(),
            cwd: std::env::temp_dir(),
            ..HeadlessReq::default()
        }
    }

    /// A JSON body, a bearer preset, a header and three checks (status,
    /// jsonpath, header): byte for byte the golden file, no warning.
    /// `HURL_GOLDEN=1` prints the text.
    #[test]
    fn the_golden_file() {
        let rt = net_rt();
        let kv = store("http://127.0.0.1:9");
        let e = export_headless(
            kv,
            rt.handle().clone(),
            &req(),
            "api/users/create",
            ExportFormat::Hurl,
        )
        .unwrap();
        if std::env::var_os("HURL_GOLDEN").is_some() {
            println!("{}", e.text);
        }
        assert_eq!(e.text, GOLDEN);
        assert!(e.warnings.is_empty(), "{:?}", e.warnings);
    }

    /// A script and SigV4 auth become comments with one warning each; a
    /// literal Basic password becomes a variable; a capture is a capture;
    /// nothing from the profile's secrets is in the file.
    #[test]
    fn scripts_and_sigv4_are_comments_and_no_secret_is_written() {
        let rt = net_rt();
        let kv = store("http://127.0.0.1:9");
        let e = export_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api/misc",
            ExportFormat::Hurl,
        )
        .unwrap();
        let t = &e.text;
        assert_eq!(e.warnings.len(), 2, "{:?}", e.warnings);
        assert_eq!(
            e.warnings
                .iter()
                .filter(|w| w.starts_with("api/misc/scripted: ") && w.contains("script"))
                .count(),
            1,
            "{:?}",
            e.warnings
        );
        assert_eq!(
            e.warnings
                .iter()
                .filter(|w| w.starts_with("api/misc/signed: ") && w.contains("AWS SigV4"))
                .count(),
            1,
            "{:?}",
            e.warnings
        );
        assert!(
            t.contains("# request pre-request script (js) not exported: hurl runs no scripts\n"),
            "{t}"
        );
        assert!(t.contains("# auth: AWS SigV4 - no hurl form here"), "{t}");
        assert!(t.contains("[BasicAuth]\nada: {{kludge_password}}\n"), "{t}");
        assert!(
            t.contains("[Captures]\nuser_id: jsonpath \"$.id\"\n"),
            "{t}"
        );
        assert!(
            !t.contains("hunter2-literal") && !t.contains("aws-secret-literal"),
            "{t}"
        );
        // The whole collection too: not one value of a secret key.
        let all = export_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api",
            ExportFormat::Hurl,
        )
        .unwrap()
        .text;
        let dev = EnvStore::new(kv).load("dev").unwrap().unwrap();
        let mut checked = 0;
        for v in dev.http.iter().chain(dev.env.iter()) {
            if v.is_masked() {
                assert!(!all.contains(&v.value), "{} leaked: {all}", v.key);
                checked += 1;
            }
        }
        assert!(checked >= SECRETS.len(), "{checked}");
        for s in SECRETS {
            assert!(!all.contains(s), "{s}");
        }
        // Every request, in tree order.
        let heads: Vec<&str> = all.lines().filter(|l| l.starts_with("# api/")).collect();
        assert_eq!(
            heads,
            [
                "# api/users/create",
                "# api/misc/scripted",
                "# api/misc/signed",
                "# api/misc/basic"
            ]
        );
    }

    /// What a `--run` fills: the profile's keys, one token variable, the
    /// literal password; `{{$uuid}}` is hurl's `newUuid`.
    #[test]
    fn the_variables_a_run_fills() {
        let rt = net_rt();
        let kv = store("http://127.0.0.1:9");
        let tab = crate::headless::open_tab(kv, rt.handle().clone(), &req()).unwrap();
        let (h, jobs) = tab.hurl_plan("api").unwrap();
        assert_eq!(jobs.len(), 4);
        let got: Vec<(&str, &Fill)> = h.vars.iter().map(|v| (v.name.as_str(), &v.fill)).collect();
        assert_eq!(
            got,
            [
                ("kludge_token", &Fill::Token),
                ("BASE", &Fill::Var),
                ("NAME", &Fill::Var),
                ("kludge_password", &Fill::Secret("hunter2-literal".into())),
            ]
        );
        let mut w = Writer::default();
        let t = w.templates(
            0,
            "p",
            "x: {{$uuid}} {{ $guid }} {{$randomInt}}\n# {{IN_COMMENT}}\n",
        );
        assert_eq!(
            t,
            "x: {{newUuid}} {{newUuid}} {{$randomInt}}\n# {{IN_COMMENT}}\n"
        );
        assert!(w.vars.is_empty(), "{:?}", w.vars);
        assert_eq!(w.warnings.len(), 1, "{:?}", w.warnings);
    }

    /// The golden file run by a real `hurl` against a local server (the
    /// variables file and the token through `hurl_run_headless`). Skipped
    /// without `hurl` on PATH. `cargo test -p kludge-tab-http
    /// real_hurl_runs_the_golden_file -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_hurl_runs_the_golden_file() {
        use crate::test_support::{respond, serve};
        let rt = net_rt();
        let base = serve(|r, s| {
            if r.path.starts_with("/token") {
                respond(
                    s,
                    200,
                    "application/json",
                    r#"{"access_token":"tok-golden","expires_in":3600}"#,
                );
            } else if r.path == "/users"
                && r.header("authorization") == Some("Bearer tok-golden")
                && r.body.contains("\"zebra\"")
            {
                respond(s, 201, "application/json", r#"{"user":{"name":"zebra"}}"#);
            } else {
                respond(s, 400, "text/plain", "unexpected");
            }
        });
        let kv = store(&base);
        let e = export_headless(
            kv.clone(),
            rt.handle().clone(),
            &req(),
            "api/users/create",
            ExportFormat::Hurl,
        )
        .unwrap();
        assert_eq!(e.text, GOLDEN);
        match crate::headless::hurl_run_headless(
            kv,
            rt.handle().clone(),
            &req(),
            "api/users/create",
            None,
            &[],
        ) {
            Err(e) if e == crate::headless::HURL_MISSING => println!("skipped: {e}"),
            Err(e) => panic!("{e}"),
            Ok(r) => {
                assert_eq!(r.exit_code, 0, "{r:?}");
                assert!(!r.file.exists());
            }
        }
    }

    #[test]
    fn keys_values_and_names() {
        assert_eq!(key("X-Api-Key"), "X-Api-Key");
        assert_eq!(key("{{H}}-x"), "{{H}}-x");
        assert_eq!(key("a b"), "\"a b\"");
        assert_eq!(key("a:b"), "\"a:b\"");
        assert_eq!(value("a#b\\c"), "a\\#b\\\\c");
        assert_eq!(quote("a\"b\\\n"), "\"a\\\"b\\\\\\n\"");
        assert_eq!(number(200.0), "200");
        assert_eq!(number(1.5), "1.5");
        assert!(is_variable("{{TOKEN}}"));
        assert!(!is_variable("Bearer {{TOKEN}}"));
        assert!(!is_variable("{{A}}{{B}}"));
        assert!(hurl_name("API_KEY") && hurl_name("a-b") && !hurl_name("a.b") && !hurl_name("1a"));
        assert_eq!(
            variables_file(&[("A".into(), "1".into()), ("B".into(), "x y".into())]).unwrap(),
            "A=1\nB=x y\n"
        );
        assert!(variables_file(&[("A".into(), "1\n2".into())]).is_err());
    }
}
