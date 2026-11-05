//! Codegen: `yC` copies the request as code - a picker of fetch (JS),
//! Python requests, HTTPie, Go net/http and Rust reqwest (`yc` stays
//! curl). Each is rendered from the request as a send would put it on
//! the wire (`live_job`): `{{KEY}}` resolved, path params filled, the
//! inherited headers, the auth as headers (Bearer / Basic / API key /
//! OAuth token; AWS SigV4 signed now, so its `x-amz-date` is the copy's
//! time), the jar's cookies. Digest and NTLM need a round trip a snippet
//! can't precompute: Python and HTTPie get their own auth option, the
//! others a comment.
//!
//! The picker's last row, [`HURL`], is not a language [`render`] knows:
//! it copies the same live request as hurl (`export/hurl.rs`, `{{KEY}}`
//! kept, auth over variables), so `render`'s indexes stay [`TARGETS`]'.

use std::collections::BTreeMap;

use crate::{ApiKeyLocation, AuthKind, BodyKind, HttpTab, StatusKind, WorkingState, apply_vars};

/// The languages, in picker order (the indexes [`render`] takes).
pub(crate) const TARGETS: [&str; 5] = [
    "fetch (JavaScript)",
    "Python requests",
    "HTTPie",
    "Go net/http",
    "Rust reqwest (blocking)",
];

/// The picker's row after [`TARGETS`]: the request as hurl.
pub(crate) const HURL: &str = "hurl ({{KEY}} kept, auth over variables)";

/// The `yC` picker's rows: [`TARGETS`], then [`HURL`].
pub(crate) fn picker_rows() -> Vec<String> {
    TARGETS
        .iter()
        .chain([&HURL])
        .map(|s| s.to_string())
        .collect()
}

/// A request body, resolved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Body {
    None,
    /// Raw / JSON / GraphQL text (its `Content-Type` is a header).
    Text(String),
    /// `application/x-www-form-urlencoded` pairs.
    Form(Vec<(String, String)>),
    /// `(name, value or path, is_file)`.
    Multipart(Vec<(String, String, bool)>),
}

/// Digest / NTLM: credentials a snippet can only pass on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Challenge {
    Digest(String, String),
    Ntlm(String, String),
}

/// The request as the wire sees it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resolved {
    pub method: String,
    /// With the query.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    pub challenge: Option<Challenge>,
}

/// Resolve `state` with `vars` (and the jar's `cookies`) into what a send
/// puts on the wire.
pub(crate) fn resolve(
    state: &WorkingState,
    vars: &BTreeMap<String, String>,
    cookies: &[(String, String)],
) -> Resolved {
    let v = |s: &str| apply_vars(s, vars);
    let method = if state.body_kind == BodyKind::GraphQL {
        "POST".to_string()
    } else {
        state.method.to_ascii_uppercase()
    };
    let mut query: Vec<(String, String)> = state
        .params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| (v(&p.key), v(&p.value)))
        .collect();
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut challenge = None;
    let a = &state.auth;
    match a.kind {
        AuthKind::Bearer if !a.bearer_token.is_empty() => headers.push((
            "Authorization".into(),
            format!("Bearer {}", v(&a.bearer_token)),
        )),
        // The request's token only when it is this profile's user's
        // (`oauth::own_tokens`); another user's is left out.
        AuthKind::OAuth2
            if !crate::oauth::own_tokens(&a.oauth, vars)
                .access_token
                .is_empty() =>
        {
            headers.push((
                "Authorization".into(),
                format!("Bearer {}", v(&a.oauth.access_token)),
            ))
        }
        AuthKind::Basic => {
            use base64::{Engine, engine::general_purpose::STANDARD as B64};
            let creds = format!("{}:{}", v(&a.basic_username), v(&a.basic_password));
            headers.push((
                "Authorization".into(),
                format!("Basic {}", B64.encode(creds)),
            ));
        }
        AuthKind::ApiKey if !a.api_key_name.is_empty() => {
            let pair = (v(&a.api_key_name), v(&a.api_key_value));
            match a.api_key_in {
                ApiKeyLocation::Header => headers.push(pair),
                ApiKeyLocation::Query => query.push(pair),
            }
        }
        AuthKind::Digest => {
            challenge = Some(Challenge::Digest(
                v(&a.basic_username),
                v(&a.basic_password),
            ))
        }
        AuthKind::Ntlm => {
            let user = v(&a.basic_username);
            let dom = v(&a.ntlm_domain);
            let user = if dom.is_empty() {
                user
            } else {
                format!("{dom}\\{user}")
            };
            challenge = Some(Challenge::Ntlm(user, v(&a.basic_password)))
        }
        _ => {}
    }
    let user_cookie = state
        .headers
        .iter()
        .any(|h| h.enabled && h.key.eq_ignore_ascii_case("cookie"));
    if !user_cookie && !cookies.is_empty() {
        let joined = cookies
            .iter()
            .map(|(k, val)| format!("{k}={val}"))
            .collect::<Vec<_>>()
            .join("; ");
        headers.push(("Cookie".into(), joined));
    }
    for h in state
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
    {
        headers.push((v(&h.key), v(&h.value)));
    }
    let has_ct = |hs: &[(String, String)]| {
        hs.iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    };
    let body = match state.body_kind {
        BodyKind::None => Body::None,
        BodyKind::Raw => {
            if !has_ct(&headers) && !state.body_content_type.trim().is_empty() {
                headers.push(("Content-Type".into(), v(state.body_content_type.trim())));
            }
            if state.body.is_empty() {
                Body::None
            } else {
                Body::Text(v(&state.body))
            }
        }
        BodyKind::Json => {
            if !has_ct(&headers) {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            Body::Text(v(&state.body))
        }
        BodyKind::GraphQL => {
            if !has_ct(&headers) {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            let vars_text = v(state.body_variables.trim());
            let variables: serde_json::Value = if vars_text.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(&vars_text).unwrap_or(serde_json::Value::String(vars_text))
            };
            Body::Text(
                serde_json::json!({ "query": v(&state.body), "variables": variables }).to_string(),
            )
        }
        BodyKind::Form => Body::Form(
            state
                .body_form
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
                .map(|p| (v(&p.key), v(&p.value)))
                .collect(),
        ),
        BodyKind::Multipart => Body::Multipart(
            state
                .body_multipart
                .iter()
                .filter(|r| r.enabled && !r.name.is_empty())
                .map(|r| (v(&r.name), v(&r.value), r.is_file))
                .collect(),
        ),
    };
    let mut url = v(&state.url);
    if !query.is_empty() {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&serde_urlencoded::to_string(&query).unwrap_or_default());
    }
    let mut r = Resolved {
        method,
        url,
        headers,
        body,
        challenge,
    };
    if a.kind == AuthKind::AwsV4
        && let Ok(keys) = crate::auth::AwsKeys::of(a, vars)
    {
        sign_now(&mut r, &keys);
    }
    r
}

/// SigV4 headers for `r` at the time of the copy.
fn sign_now(r: &mut Resolved, keys: &crate::auth::AwsKeys) {
    let Ok(method) = reqwest::Method::from_bytes(r.method.as_bytes()) else {
        return;
    };
    let mut b = reqwest::Client::new().request(method, &r.url);
    for (k, v) in &r.headers {
        b = b.header(k, v);
    }
    match &r.body {
        Body::Text(t) => b = b.body(t.clone()),
        Body::Form(pairs) => b = b.body(serde_urlencoded::to_string(pairs).unwrap_or_default()),
        _ => {}
    }
    let Ok(mut req) = b.build() else { return };
    let t = kludge_sigv4::AmzTime::at(std::time::SystemTime::now());
    if crate::auth::sign_aws(&mut req, keys, &t).is_ok() {
        for name in [
            "x-amz-date",
            "x-amz-security-token",
            "x-amz-content-sha256",
            "authorization",
        ] {
            if let Some(val) = req.headers().get(name).and_then(|h| h.to_str().ok()) {
                r.headers.push((name.to_string(), val.to_string()));
            }
        }
    }
}

/// A double-quoted string literal (JSON's escapes: valid in JavaScript,
/// Python, Go and Rust alike).
fn lit(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn sh(s: &str) -> String {
    shell_words::quote(s).into_owned()
}

fn content_type(r: &Resolved) -> Option<&str> {
    r.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.as_str())
}

/// `r` as `fetch` (an ES module / an async context).
pub(crate) fn fetch(r: &Resolved) -> String {
    let mut out = String::new();
    if let Some(c) = &r.challenge {
        out.push_str(&format!(
            "// {}: fetch can't answer the challenge itself\n",
            challenge_name(c)
        ));
    }
    if let Body::Multipart(parts) = &r.body {
        out.push_str("const form = new FormData();\n");
        for (n, val, file) in parts {
            if *file {
                out.push_str(&format!(
                    "form.append({}, new Blob([/* the bytes of {val} */]), {});\n",
                    lit(n),
                    lit(file_name(val))
                ));
            } else {
                out.push_str(&format!("form.append({}, {});\n", lit(n), lit(val)));
            }
        }
    }
    out.push_str(&format!(
        "const response = await fetch({}, {{\n",
        lit(&r.url)
    ));
    out.push_str(&format!("  method: {},\n", lit(&r.method)));
    if !r.headers.is_empty() {
        out.push_str("  headers: {\n");
        for (k, v) in &r.headers {
            out.push_str(&format!("    {}: {},\n", lit(k), lit(v)));
        }
        out.push_str("  },\n");
    }
    match &r.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!("  body: {},\n", lit(t))),
        Body::Form(pairs) => {
            out.push_str("  body: new URLSearchParams([\n");
            for (k, v) in pairs {
                out.push_str(&format!("    [{}, {}],\n", lit(k), lit(v)));
            }
            out.push_str("  ]),\n");
        }
        Body::Multipart(_) => out.push_str("  body: form,\n"),
    }
    out.push_str("});\nconsole.log(response.status, await response.text());\n");
    out
}

fn challenge_name(c: &Challenge) -> &'static str {
    match c {
        Challenge::Digest(..) => "Digest auth",
        Challenge::Ntlm(..) => "NTLM auth",
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// `r` as Python `requests`.
pub(crate) fn python(r: &Resolved) -> String {
    let mut out = String::from("import requests\n");
    match &r.challenge {
        Some(Challenge::Digest(..)) => out.push_str("from requests.auth import HTTPDigestAuth\n"),
        Some(Challenge::Ntlm(..)) => {
            out.push_str("from requests_ntlm import HttpNtlmAuth  # pip install requests-ntlm\n")
        }
        None => {}
    }
    out.push_str(&format!("\nurl = {}\n", lit(&r.url)));
    let mut args = vec![lit(&r.method), "url".to_string()];
    // A multipart body gets its own Content-Type from requests.
    let headers: Vec<&(String, String)> = r
        .headers
        .iter()
        .filter(|(k, _)| {
            !(matches!(r.body, Body::Multipart(_)) && k.eq_ignore_ascii_case("content-type"))
        })
        .collect();
    if !headers.is_empty() {
        out.push_str("headers = {\n");
        for (k, v) in headers {
            out.push_str(&format!("    {}: {},\n", lit(k), lit(v)));
        }
        out.push_str("}\n");
        args.push("headers=headers".into());
    }
    match &r.body {
        Body::None => {}
        Body::Text(t) => {
            out.push_str(&format!("data = {}\n", lit(t)));
            args.push("data=data.encode()".into());
        }
        Body::Form(pairs) => {
            out.push_str("data = [\n");
            for (k, v) in pairs {
                out.push_str(&format!("    ({}, {}),\n", lit(k), lit(v)));
            }
            out.push_str("]\n");
            args.push("data=data".into());
        }
        Body::Multipart(parts) => {
            out.push_str("files = [\n");
            for (n, val, file) in parts {
                if *file {
                    out.push_str(&format!(
                        "    ({}, ({}, open({}, \"rb\"))),\n",
                        lit(n),
                        lit(file_name(val)),
                        lit(val)
                    ));
                } else {
                    out.push_str(&format!("    ({}, (None, {})),\n", lit(n), lit(val)));
                }
            }
            out.push_str("]\n");
            args.push("files=files".into());
        }
    }
    match &r.challenge {
        Some(Challenge::Digest(u, p)) => {
            args.push(format!("auth=HTTPDigestAuth({}, {})", lit(u), lit(p)))
        }
        Some(Challenge::Ntlm(u, p)) => {
            args.push(format!("auth=HttpNtlmAuth({}, {})", lit(u), lit(p)))
        }
        None => {}
    }
    out.push_str(&format!(
        "\nresponse = requests.request({})\nprint(response.status_code)\nprint(response.text)\n",
        args.join(", ")
    ));
    out
}

/// `r` as an `http` (HTTPie) command.
pub(crate) fn httpie(r: &Resolved) -> String {
    let mut parts: Vec<String> = vec!["http".into()];
    match &r.challenge {
        Some(Challenge::Digest(u, p)) => {
            parts.push("--auth-type=digest".into());
            parts.push(format!("--auth={}", sh(&format!("{u}:{p}"))));
        }
        Some(Challenge::Ntlm(u, p)) => {
            parts.push("--auth-type=ntlm".into());
            parts.push(format!("--auth={}", sh(&format!("{u}:{p}"))));
        }
        None => {}
    }
    match &r.body {
        Body::Form(_) => parts.push("--form".into()),
        Body::Multipart(_) => parts.push("--multipart".into()),
        Body::Text(t) => parts.push(format!("--raw={}", sh(t))),
        Body::None => {}
    }
    parts.push(r.method.clone());
    let head = parts.join(" ");
    let mut parts: Vec<String> = vec![sh(&r.url)];
    for (k, v) in &r.headers {
        if matches!(r.body, Body::Multipart(_)) && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        parts.push(sh(&format!("{k}:{v}")));
    }
    match &r.body {
        Body::Form(pairs) => {
            for (k, v) in pairs {
                parts.push(sh(&format!("{k}={v}")));
            }
        }
        Body::Multipart(ps) => {
            for (n, v, file) in ps {
                parts.push(sh(&if *file {
                    format!("{n}@{v}")
                } else {
                    format!("{n}={v}")
                }));
            }
        }
        _ => {}
    }
    let mut out = head;
    for p in &parts {
        out.push_str(" \\\n  ");
        out.push_str(p);
    }
    out.push('\n');
    out
}

/// `r` as a Go program over `net/http`.
pub(crate) fn go(r: &Resolved) -> String {
    let mut imports = vec!["fmt", "io", "net/http"];
    let mut pre = String::new();
    let body_expr = match &r.body {
        Body::None => "nil".to_string(),
        Body::Text(t) => {
            imports.push("strings");
            format!("strings.NewReader({})", lit(t))
        }
        Body::Form(pairs) => {
            imports.push("strings");
            imports.push("net/url");
            pre.push_str("\tform := url.Values{}\n");
            for (k, v) in pairs {
                pre.push_str(&format!("\tform.Add({}, {})\n", lit(k), lit(v)));
            }
            "strings.NewReader(form.Encode())".to_string()
        }
        Body::Multipart(parts) => {
            imports.extend(["bytes", "mime/multipart"]);
            if parts.iter().any(|p| p.2) {
                imports.extend(["os", "path/filepath"]);
            }
            pre.push_str("\tvar buf bytes.Buffer\n\tw := multipart.NewWriter(&buf)\n");
            for (n, v, file) in parts {
                if *file {
                    pre.push_str(&format!(
                        "\tif f, err := os.Open({p}); err == nil {{\n\t\tpart, _ := w.CreateFormFile({n}, filepath.Base({p}))\n\t\tio.Copy(part, f)\n\t\tf.Close()\n\t}}\n",
                        p = lit(v),
                        n = lit(n)
                    ));
                } else {
                    pre.push_str(&format!("\tw.WriteField({}, {})\n", lit(n), lit(v)));
                }
            }
            pre.push_str("\tw.Close()\n");
            "&buf".to_string()
        }
    };
    imports.sort();
    imports.dedup();
    let mut out = String::from("package main\n\nimport (\n");
    for i in &imports {
        out.push_str(&format!("\t\"{i}\"\n"));
    }
    out.push_str(")\n\nfunc main() {\n");
    if let Some(c) = &r.challenge {
        out.push_str(&format!(
            "\t// {}: answer the 401 challenge (not generated)\n",
            challenge_name(c)
        ));
    }
    out.push_str(&pre);
    out.push_str(&format!(
        "\treq, err := http.NewRequest({}, {}, {body_expr})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n",
        lit(&r.method),
        lit(&r.url)
    ));
    for (k, v) in &r.headers {
        if matches!(r.body, Body::Multipart(_)) && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        out.push_str(&format!("\treq.Header.Set({}, {})\n", lit(k), lit(v)));
    }
    match &r.body {
        Body::Multipart(_) => {
            out.push_str("\treq.Header.Set(\"Content-Type\", w.FormDataContentType())\n")
        }
        Body::Form(_) if content_type(r).is_none() => out.push_str(
            "\treq.Header.Set(\"Content-Type\", \"application/x-www-form-urlencoded\")\n",
        ),
        _ => {}
    }
    out.push_str(
        "\tresp, err := http.DefaultClient.Do(req)\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\tdefer resp.Body.Close()\n\tout, _ := io.ReadAll(resp.Body)\n\tfmt.Println(resp.Status)\n\tfmt.Println(string(out))\n}\n",
    );
    out
}

/// `r` as Rust over `reqwest::blocking`.
pub(crate) fn rust(r: &Resolved) -> String {
    let mut out = String::new();
    let multipart = matches!(r.body, Body::Multipart(_));
    out.push_str(&format!(
        "// Cargo.toml: reqwest = {{ version = \"0.12\", features = [\"blocking\"{}] }}\n",
        if multipart { ", \"multipart\"" } else { "" }
    ));
    if let Some(c) = &r.challenge {
        out.push_str(&format!(
            "// {}: answer the 401 challenge (not generated)\n",
            challenge_name(c)
        ));
    }
    out.push_str("fn main() -> Result<(), Box<dyn std::error::Error>> {\n");
    if let Body::Multipart(parts) = &r.body {
        out.push_str("    let form = reqwest::blocking::multipart::Form::new()");
        for (n, v, file) in parts {
            if *file {
                out.push_str(&format!("\n        .file({}, {})?", lit(n), lit(v)));
            } else {
                out.push_str(&format!("\n        .text({}, {})", lit(n), lit(v)));
            }
        }
        out.push_str(";\n");
    }
    out.push_str(&format!(
        "    let response = reqwest::blocking::Client::new()\n        .request(reqwest::Method::from_bytes({}.as_bytes())?, {})\n",
        lit(&r.method),
        lit(&r.url)
    ));
    for (k, v) in &r.headers {
        if multipart && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        out.push_str(&format!("        .header({}, {})\n", lit(k), lit(v)));
    }
    match &r.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!("        .body({})\n", lit(t))),
        Body::Form(pairs) => {
            let list: Vec<String> = pairs
                .iter()
                .map(|(k, v)| format!("({}, {})", lit(k), lit(v)))
                .collect();
            out.push_str(&format!("        .form(&[{}])\n", list.join(", ")));
        }
        Body::Multipart(_) => out.push_str("        .multipart(form)\n"),
    }
    out.push_str(
        "        .send()?;\n    println!(\"{}\", response.status());\n    println!(\"{}\", response.text()?);\n    Ok(())\n}\n",
    );
    out
}

/// `r` in target `i` of [`TARGETS`].
pub(crate) fn render(i: usize, r: &Resolved) -> String {
    match i {
        0 => fetch(r),
        1 => python(r),
        2 => httpie(r),
        3 => go(r),
        _ => rust(r),
    }
}

impl HttpTab {
    /// `yC`: the language picker.
    pub(crate) fn start_codegen(&mut self) {
        if self.url.trim().is_empty() {
            self.set_status("copy as code: URL is empty".into(), StatusKind::Error);
            return;
        }
        self.popup = Some(crate::popup::Popup::pick(
            "copy the request as code",
            picker_rows(),
            crate::popup::PickKind::Codegen,
        ));
    }

    /// The picker's choice: render the live request and copy it (row
    /// `TARGETS.len()` is [`HURL`]: `copy_as_hurl`).
    pub(crate) fn copy_as_code(&mut self, i: usize) {
        if i >= TARGETS.len() {
            self.copy_as_hurl();
            return;
        }
        let job = self.live_job();
        let r = resolve(&job.state, &job.env_vars, &job.cookies);
        let text = render(i, &r);
        let lines = text.lines().count();
        match self.clip.set(&text) {
            Ok(()) => self.set_status(
                format!(
                    "copied as {} ({lines} lines; vars and secrets resolved)",
                    TARGETS[i.min(TARGETS.len() - 1)]
                ),
                StatusKind::Info,
            ),
            Err(e) => self.set_status(format!("copy: {e}"), StatusKind::Error),
        }
    }

    /// The live request (`live_hurl`: the working copy, as a send or `yc`
    /// takes it) as hurl on the clipboard; the status names what hurl
    /// cannot say (scripts, Digest / NTLM / SigV4, some checks).
    pub(crate) fn copy_as_hurl(&mut self) {
        let hurl = self.live_hurl();
        let lines = hurl.text.lines().count();
        match self.clip.set(&hurl.text) {
            Ok(()) => self.set_status(
                format!(
                    "copied as hurl ({lines} lines; {{{{KEY}}}} kept){}",
                    crate::export::hurl::warning_note(&hurl.warnings)
                ),
                StatusKind::Info,
            ),
            Err(e) => self.set_status(format!("copy: {e}"), StatusKind::Error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Auth, KvPair, MultipartRow};

    fn kv(k: &str, v: &str) -> KvPair {
        KvPair {
            key: k.into(),
            value: v.into(),
            enabled: true,
            secret: false,
        }
    }

    /// The fixture: a JSON POST with a query param, a header, a bearer
    /// token from a var.
    fn fixture() -> Resolved {
        let state = WorkingState {
            method: "POST".into(),
            url: "{{base}}/v1/users".into(),
            headers: vec![kv("X-Trace", "abc")],
            params: vec![kv("dry", "1")],
            body: r#"{"name":"Ada"}"#.into(),
            body_kind: BodyKind::Json,
            body_content_type: String::new(),
            body_variables: String::new(),
            body_form: Vec::new(),
            body_multipart: Vec::new(),
            auth: Auth {
                kind: AuthKind::Bearer,
                bearer_token: "{{tok}}".into(),
                ..Auth::default()
            },
        };
        let vars: BTreeMap<String, String> = [
            ("base".to_string(), "https://api.example.com".to_string()),
            ("tok".to_string(), "t0k".to_string()),
        ]
        .into();
        resolve(&state, &vars, &[])
    }

    #[test]
    fn the_fixture_resolves() {
        let r = fixture();
        assert_eq!(r.url, "https://api.example.com/v1/users?dry=1");
        assert_eq!(
            r.headers,
            vec![
                ("Authorization".to_string(), "Bearer t0k".to_string()),
                ("X-Trace".to_string(), "abc".to_string()),
                ("Content-Type".to_string(), "application/json".to_string()),
            ]
        );
        assert_eq!(r.body, Body::Text(r#"{"name":"Ada"}"#.into()));
    }

    #[test]
    fn fetch_snapshot() {
        assert_eq!(
            fetch(&fixture()),
            r#"const response = await fetch("https://api.example.com/v1/users?dry=1", {
  method: "POST",
  headers: {
    "Authorization": "Bearer t0k",
    "X-Trace": "abc",
    "Content-Type": "application/json",
  },
  body: "{\"name\":\"Ada\"}",
});
console.log(response.status, await response.text());
"#
        );
    }

    #[test]
    fn python_snapshot() {
        assert_eq!(
            python(&fixture()),
            r#"import requests

url = "https://api.example.com/v1/users?dry=1"
headers = {
    "Authorization": "Bearer t0k",
    "X-Trace": "abc",
    "Content-Type": "application/json",
}
data = "{\"name\":\"Ada\"}"

response = requests.request("POST", url, headers=headers, data=data.encode())
print(response.status_code)
print(response.text)
"#
        );
    }

    #[test]
    fn httpie_snapshot() {
        assert_eq!(
            httpie(&fixture()),
            r#"http --raw='{"name":"Ada"}' POST \
  'https://api.example.com/v1/users?dry=1' \
  'Authorization:Bearer t0k' \
  X-Trace:abc \
  Content-Type:application/json
"#
        );
    }

    #[test]
    fn go_snapshot() {
        assert_eq!(
            go(&fixture()),
            "package main\n\nimport (\n\t\"fmt\"\n\t\"io\"\n\t\"net/http\"\n\t\"strings\"\n)\n\nfunc main() {\n\treq, err := http.NewRequest(\"POST\", \"https://api.example.com/v1/users?dry=1\", strings.NewReader(\"{\\\"name\\\":\\\"Ada\\\"}\"))\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\treq.Header.Set(\"Authorization\", \"Bearer t0k\")\n\treq.Header.Set(\"X-Trace\", \"abc\")\n\treq.Header.Set(\"Content-Type\", \"application/json\")\n\tresp, err := http.DefaultClient.Do(req)\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\tdefer resp.Body.Close()\n\tout, _ := io.ReadAll(resp.Body)\n\tfmt.Println(resp.Status)\n\tfmt.Println(string(out))\n}\n"
        );
    }

    #[test]
    fn rust_snapshot() {
        assert_eq!(
            rust(&fixture()),
            r#"// Cargo.toml: reqwest = { version = "0.12", features = ["blocking"] }
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let response = reqwest::blocking::Client::new()
        .request(reqwest::Method::from_bytes("POST".as_bytes())?, "https://api.example.com/v1/users?dry=1")
        .header("Authorization", "Bearer t0k")
        .header("X-Trace", "abc")
        .header("Content-Type", "application/json")
        .body("{\"name\":\"Ada\"}")
        .send()?;
    println!("{}", response.status());
    println!("{}", response.text()?);
    Ok(())
}
"#
        );
    }

    /// Forms, multipart and the challenge kinds in each target.
    #[test]
    fn forms_multipart_and_challenges() {
        let mut state = WorkingState {
            method: "POST".into(),
            url: "https://x.example/up".into(),
            headers: Vec::new(),
            params: Vec::new(),
            body: String::new(),
            body_kind: BodyKind::Form,
            body_content_type: String::new(),
            body_variables: String::new(),
            body_form: vec![kv("a", "1"), kv("b", "two words")],
            body_multipart: Vec::new(),
            auth: Auth {
                kind: AuthKind::Digest,
                basic_username: "u".into(),
                basic_password: "p".into(),
                ..Auth::default()
            },
        };
        let r = resolve(&state, &BTreeMap::new(), &[("sid".into(), "1".into())]);
        assert!(python(&r).contains("auth=HTTPDigestAuth(\"u\", \"p\")"));
        assert!(python(&r).contains("(\"b\", \"two words\")"));
        assert!(httpie(&r).contains("--auth-type=digest"));
        assert!(httpie(&r).contains("--form"));
        assert!(fetch(&r).contains("new URLSearchParams"));
        assert!(
            go(&r).contains("form.Add(\"a\", \"1\")") && go(&r).contains("x-www-form-urlencoded")
        );
        assert!(rust(&r).contains(".form(&[(\"a\", \"1\"), (\"b\", \"two words\")])"));
        assert!(rust(&r).contains("Digest auth"));
        assert!(r.headers.contains(&("Cookie".into(), "sid=1".into())));
        state.body_kind = BodyKind::Multipart;
        state.body_multipart = vec![
            MultipartRow {
                enabled: true,
                name: "note".into(),
                value: "hi".into(),
                is_file: false,
                content_type: String::new(),
            },
            MultipartRow {
                enabled: true,
                name: "doc".into(),
                value: "/tmp/a.pdf".into(),
                is_file: true,
                content_type: String::new(),
            },
        ];
        state.auth.kind = AuthKind::Ntlm;
        state.auth.ntlm_domain = "CORP".into();
        let r = resolve(&state, &BTreeMap::new(), &[]);
        assert!(python(&r).contains("(\"doc\", (\"a.pdf\", open(\"/tmp/a.pdf\", \"rb\")))"));
        assert!(python(&r).contains("HttpNtlmAuth(\"CORP\\\\u\", \"p\")"));
        assert!(httpie(&r).contains("doc@/tmp/a.pdf"));
        assert!(go(&r).contains("w.CreateFormFile(\"doc\""));
        assert!(rust(&r).contains(".file(\"doc\", \"/tmp/a.pdf\")?"));
        assert!(rust(&r).contains("\"multipart\""));
    }

    #[test]
    fn sigv4_is_signed_at_copy_time() {
        let state = WorkingState {
            method: "GET".into(),
            url: "https://example.amazonaws.com/".into(),
            headers: Vec::new(),
            params: Vec::new(),
            body: String::new(),
            body_kind: BodyKind::None,
            body_content_type: String::new(),
            body_variables: String::new(),
            body_form: Vec::new(),
            body_multipart: Vec::new(),
            auth: Auth {
                kind: AuthKind::AwsV4,
                aws_access_key_id: "AK".into(),
                aws_secret_access_key: "SK".into(),
                aws_region: "us-east-1".into(),
                aws_service: "execute-api".into(),
                ..Auth::default()
            },
        };
        let r = resolve(&state, &BTreeMap::new(), &[]);
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "authorization"
                    && v.starts_with("AWS4-HMAC-SHA256 Credential=AK/"))
        );
        assert!(r.headers.iter().any(|(k, _)| k == "x-amz-date"));
    }
}
