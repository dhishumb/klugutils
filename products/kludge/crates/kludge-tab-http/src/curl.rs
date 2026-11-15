//! cURL both ways. `yc` copies the request as a `curl` command, exactly
//! what a send would put on the wire: `{{KEY}}` resolved (secrets
//! included - it is a command to run), the inherited headers and auth,
//! the cookie jar's cookies, the profile's connection keys (`-k`, `-x`,
//! `--max-time`). The other way, `parse_curl` (lib.rs) reads one: `I`
//! from the clipboard, a paste of `curl ...` into the URL field, and
//! `kludge http import --curl` (`import::curl_request`).

use std::collections::BTreeMap;

use crate::{
    ApiKeyLocation, AuthKind, BodyKind, HttpTab, METHODS, ParsedCurl, StatusKind, WorkingState,
    apply_vars, conn::Conn,
};

fn q(s: &str) -> String {
    shell_words::quote(s).into_owned()
}

/// `state` as a multi-line `curl` command with `vars` applied.
pub(crate) fn to_curl(
    state: &WorkingState,
    vars: &BTreeMap<String, String>,
    cookies: &[(String, String)],
    conn: &Conn,
) -> String {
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
    let mut user: Option<String> = None;
    // curl's own flags for the challenge / signing kinds.
    let mut auth_flag: Option<String> = None;
    match state.auth.kind {
        AuthKind::Digest | AuthKind::Ntlm => {
            let name = v(&state.auth.basic_username);
            let domain = v(&state.auth.ntlm_domain);
            let name = if state.auth.kind == AuthKind::Ntlm && !domain.is_empty() {
                format!("{domain}\\{name}")
            } else {
                name
            };
            user = Some(format!("{name}:{}", v(&state.auth.basic_password)));
            auth_flag = Some(if state.auth.kind == AuthKind::Digest {
                "--digest".into()
            } else {
                "--ntlm".into()
            });
        }
        AuthKind::AwsV4 => {
            user = Some(format!(
                "{}:{}",
                v(&state.auth.aws_access_key_id),
                v(&state.auth.aws_secret_access_key)
            ));
            auth_flag = Some(format!(
                "--aws-sigv4 {}",
                q(&format!(
                    "aws:amz:{}:{}",
                    v(&state.auth.aws_region),
                    v(&state.auth.aws_service)
                ))
            ));
            if !state.auth.aws_session_token.is_empty() {
                headers.push((
                    "x-amz-security-token".into(),
                    v(&state.auth.aws_session_token),
                ));
            }
        }
        _ => {}
    }
    match state.auth.kind {
        AuthKind::Bearer if !state.auth.bearer_token.is_empty() => headers.push((
            "Authorization".into(),
            format!("Bearer {}", v(&state.auth.bearer_token)),
        )),
        // The request's token only when it is this profile's user's
        // (`oauth::own_tokens`); another user's is left out.
        AuthKind::OAuth2
            if !crate::oauth::own_tokens(&state.auth.oauth, vars)
                .access_token
                .is_empty() =>
        {
            headers.push((
                "Authorization".into(),
                format!("Bearer {}", v(&state.auth.oauth.access_token)),
            ))
        }
        AuthKind::Basic => {
            user = Some(format!(
                "{}:{}",
                v(&state.auth.basic_username),
                v(&state.auth.basic_password)
            ))
        }
        AuthKind::ApiKey if !state.auth.api_key_name.is_empty() => {
            let pair = (v(&state.auth.api_key_name), v(&state.auth.api_key_value));
            match state.auth.api_key_in {
                ApiKeyLocation::Header => headers.push(pair),
                ApiKeyLocation::Query => query.push(pair),
            }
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
            .map(|(k, v)| format!("{k}={v}"))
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
    let has_ct = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let mut data: Vec<String> = Vec::new();
    match state.body_kind {
        BodyKind::None => {}
        BodyKind::Raw => {
            if !has_ct && !state.body_content_type.trim().is_empty() {
                headers.push(("Content-Type".into(), v(state.body_content_type.trim())));
            }
            if !state.body.is_empty() {
                data.push(format!("--data-raw {}", q(&v(&state.body))));
            }
        }
        BodyKind::Json => {
            if !has_ct {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            data.push(format!("--data-raw {}", q(&v(&state.body))));
        }
        BodyKind::GraphQL => {
            if !has_ct {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            let vars_text = v(state.body_variables.trim());
            let variables: serde_json::Value = if vars_text.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(&vars_text).unwrap_or(serde_json::Value::String(vars_text))
            };
            let payload = serde_json::json!({ "query": v(&state.body), "variables": variables });
            data.push(format!("--data-raw {}", q(&payload.to_string())));
        }
        BodyKind::Form => {
            for p in state
                .body_form
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
            {
                data.push(format!(
                    "--data-urlencode {}",
                    q(&format!("{}={}", v(&p.key), v(&p.value)))
                ));
            }
        }
        BodyKind::Multipart => {
            for r in state
                .body_multipart
                .iter()
                .filter(|r| r.enabled && !r.name.is_empty())
            {
                let val = if r.is_file {
                    format!("@{}", v(&r.value))
                } else {
                    v(&r.value)
                };
                data.push(format!("-F {}", q(&format!("{}={val}", v(&r.name)))));
            }
        }
    }
    let mut url = v(&state.url);
    if !query.is_empty() {
        let qs = serde_urlencoded::to_string(&query).unwrap_or_default();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&qs);
    }
    let mut parts: Vec<String> = Vec::new();
    let has_body = !data.is_empty();
    if !(method == "GET" && !has_body || method == "POST" && has_body) {
        parts.push(format!("-X {method}"));
    }
    parts.push(q(&url));
    if let Some(f) = auth_flag {
        parts.push(f);
    }
    if let Some(u) = user {
        parts.push(format!("-u {}", q(&u)));
    }
    for (k, val) in headers {
        parts.push(format!("-H {}", q(&format!("{k}: {val}"))));
    }
    parts.extend(data);
    if conn.follow_redirects {
        parts.push("-L".into());
        if conn.max_redirects != crate::default_max_redirects() {
            parts.push(format!("--max-redirs {}", conn.max_redirects));
        }
    }
    if conn.timeout_ms > 0 && conn.timeout_ms != crate::default_timeout_ms() {
        let secs = conn.timeout_ms as f64 / 1000.0;
        parts.push(format!("--max-time {secs}"));
    }
    if !conn.tls_verify {
        parts.push("-k".into());
    }
    if let Some(p) = &conn.proxy {
        parts.push(format!("-x {}", q(&v(p))));
    }
    if let Some(c) = &conn.client_cert {
        parts.push(format!("--cert {}", q(c)));
    }
    if let Some(k) = &conn.client_key {
        parts.push(format!("--key {}", q(k)));
    }
    if let Some(c) = &conn.ca_cert {
        parts.push(format!("--cacert {}", q(c)));
    }
    let mut out = String::from("curl");
    for (i, p) in parts.iter().enumerate() {
        if i == 0 {
            out.push(' ');
        } else {
            out.push_str(" \\\n  ");
        }
        out.push_str(p);
    }
    out
}

impl HttpTab {
    /// `yc`: the live request as a `curl` command on the clipboard.
    pub(crate) fn copy_as_curl(&mut self) {
        if self.url.trim().is_empty() {
            self.set_status("yank curl: URL is empty".into(), StatusKind::Error);
            return;
        }
        let job = self.live_job();
        let cmd = to_curl(&job.state, &job.env_vars, &job.cookies, &job.conn);
        let lines = cmd.lines().count();
        self.clip_set(&cmd, &format!("as curl ({lines} line(s), vars resolved)"));
    }

    /// Fill the live request from a parsed `curl` command.
    pub(crate) fn apply_curl(&mut self, parsed: ParsedCurl) {
        self.method_idx = METHODS
            .iter()
            .position(|m| m.eq_ignore_ascii_case(&parsed.method))
            .unwrap_or(0);
        self.url = parsed.url;
        self.params = parsed.params;
        self.headers = parsed.headers;
        if let Some(body) = parsed.body {
            self.body_kind = parsed.body_kind.unwrap_or(BodyKind::Raw);
            self.body = body;
            if let Some(ct) = parsed.body_content_type {
                self.body_content_type = ct;
            }
        }
        if let Some(form) = parsed.body_form {
            self.body_kind = BodyKind::Form;
            self.body_form = form;
        }
        if !parsed.multipart.is_empty() {
            self.body_kind = BodyKind::Multipart;
            self.body_multipart = parsed.multipart;
        }
        if let (Some(u), Some(p)) = (parsed.basic_user, parsed.basic_pass) {
            self.auth.kind = AuthKind::Basic;
            self.auth.basic_username = u;
            self.auth.basic_password = p;
        }
        if let Some(t) = parsed.timeout_ms {
            self.timeout_ms = t;
        }
        if parsed.follow_redirects {
            self.follow_redirects = true;
        }
        self.dirty = true;
        self.set_status(
            format!(
                "curl imported | {} {} | {} header(s) | {} param(s)",
                METHODS[self.method_idx],
                if self.url.is_empty() {
                    "(no url)"
                } else {
                    self.url.as_str()
                },
                self.headers.len(),
                self.params.len()
            ),
            StatusKind::Info,
        );
    }

    /// A paste into the URL field that is a `curl` command fills the whole
    /// request. Returns whether it was one.
    pub(crate) fn paste_curl_into_url(&mut self, text: &str) -> bool {
        let t = text.trim_start().trim_start_matches("$ ");
        if !(t.starts_with("curl ") || t.starts_with("curl\t") || t.starts_with("curl\\")) {
            return false;
        }
        match crate::parse_curl(t) {
            Some(p) => {
                self.edit_target = None;
                self.apply_curl(p);
                true
            }
            None => false,
        }
    }
}

/// A request made from a curl command (`kludge http import --curl`), named
/// `METHOD /path`.
pub(crate) fn request_from(parsed: ParsedCurl) -> crate::SavedRequest {
    let path = crate::split_url_parts(&parsed.url).path;
    let name = format!(
        "{} {}",
        parsed.method,
        if path.is_empty() { "/" } else { path.as_str() }
    );
    let mut r = crate::import::blank_request(&name, &parsed.method);
    r.url = parsed.url;
    r.params = parsed.params;
    r.headers = parsed.headers;
    if let Some(body) = parsed.body {
        r.body_kind = parsed.body_kind.unwrap_or(BodyKind::Raw);
        r.body = body;
        if let Some(ct) = parsed.body_content_type {
            r.body_content_type = ct;
        }
    }
    if let Some(form) = parsed.body_form {
        r.body_kind = BodyKind::Form;
        r.body_form = form;
    }
    if !parsed.multipart.is_empty() {
        r.body_kind = BodyKind::Multipart;
        r.body_multipart = parsed.multipart;
    }
    if let (Some(u), Some(p)) = (parsed.basic_user, parsed.basic_pass) {
        r.auth.kind = AuthKind::Basic;
        r.auth.basic_username = u;
        r.auth.basic_password = p;
    }
    if let Some(t) = parsed.timeout_ms {
        r.timeout_ms = t;
    }
    r.follow_redirects = parsed.follow_redirects || r.follow_redirects;
    r
}

/// An enabled key / value row (tests).
#[cfg(test)]
pub(crate) fn header(k: &str, v: &str) -> crate::KvPair {
    crate::import::kv(k, v, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Auth, MultipartRow, parse_curl};

    fn state() -> WorkingState {
        WorkingState {
            method: "POST".into(),
            url: "https://{{host}}/v1/users".into(),
            headers: vec![
                header("X-Trace", "{{trace}}"),
                header("Accept", "application/json"),
            ],
            params: vec![
                header("page", "2"),
                header("q", "a b&c"),
                crate::import::kv("off", "1", false),
            ],
            body: "{\"name\":\"O'Brien\"}".into(),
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
        }
    }

    fn vars() -> BTreeMap<String, String> {
        [
            ("host", "api.example.com"),
            ("trace", "t-1"),
            ("tok", "s3cret"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    #[test]
    fn curl_round_trips_through_parse_curl() {
        let conn = Conn::plain(5_000, true, 10);
        let cmd = to_curl(&state(), &vars(), &[("sid".into(), "x".into())], &conn);
        assert!(
            cmd.starts_with("curl 'https://api.example.com/v1/users?page=2&q=a+b%26c' \\\n"),
            "{cmd}"
        );
        assert!(cmd.contains("-H 'Authorization: Bearer s3cret'"), "{cmd}");
        assert!(cmd.contains("--max-time 5"), "{cmd}");
        assert!(
            !cmd.contains("-X POST"),
            "POST with a body is implied: {cmd}"
        );
        let p = parse_curl(&cmd).expect("parses back");
        assert_eq!(p.method, "POST");
        assert_eq!(p.url, "https://api.example.com/v1/users");
        let params: Vec<(&str, &str)> = p
            .params
            .iter()
            .map(|x| (x.key.as_str(), x.value.as_str()))
            .collect();
        assert_eq!(params, vec![("page", "2"), ("q", "a b&c")]);
        let headers: Vec<(&str, &str)> = p
            .headers
            .iter()
            .map(|x| (x.key.as_str(), x.value.as_str()))
            .collect();
        assert_eq!(
            headers,
            vec![
                ("Authorization", "Bearer s3cret"),
                ("Cookie", "sid=x"),
                ("X-Trace", "t-1"),
                ("Accept", "application/json"),
                ("Content-Type", "application/json"),
            ]
        );
        assert_eq!(p.body.as_deref(), Some("{\"name\":\"O'Brien\"}"));
        assert_eq!(p.body_kind, Some(BodyKind::Json));
        assert_eq!(p.timeout_ms, Some(5_000));
        assert!(p.follow_redirects);

        // Basic auth, a form body, multipart, GET, -X for others.
        let mut s = state();
        s.method = "PUT".into();
        s.auth = Auth {
            kind: AuthKind::Basic,
            basic_username: "ada".into(),
            basic_password: "p w".into(),
            ..Auth::default()
        };
        s.body_kind = BodyKind::Form;
        s.body_form = vec![header("a", "1"), header("b", "x y")];
        let cmd = to_curl(&s, &vars(), &[], &Conn::plain(30_000, false, 10));
        let p = parse_curl(&cmd).unwrap();
        assert_eq!(p.method, "PUT");
        assert_eq!(
            (p.basic_user.as_deref(), p.basic_pass.as_deref()),
            (Some("ada"), Some("p w"))
        );
        let form: Vec<(&str, &str)> = p
            .body_form
            .as_ref()
            .unwrap()
            .iter()
            .map(|x| (x.key.as_str(), x.value.as_str()))
            .collect();
        assert_eq!(form, vec![("a", "1"), ("b", "x y")]);
        assert!(!cmd.contains("-L") && !cmd.contains("--max-time"), "{cmd}");
        s.body_kind = BodyKind::Multipart;
        s.body_multipart = vec![MultipartRow {
            enabled: true,
            name: "file".into(),
            value: "/tmp/a.png".into(),
            is_file: true,
            content_type: String::new(),
        }];
        let p = parse_curl(&to_curl(&s, &vars(), &[], &Conn::plain(0, false, 0))).unwrap();
        assert_eq!(p.multipart.len(), 1);
        assert!(p.multipart[0].is_file && p.multipart[0].value == "/tmp/a.png");
        s.method = "GET".into();
        s.body_kind = BodyKind::None;
        let cmd = to_curl(&s, &vars(), &[], &Conn::plain(0, false, 0));
        assert!(!cmd.contains("-X"), "{cmd}");
        assert_eq!(parse_curl(&cmd).unwrap().method, "GET");
    }
}
