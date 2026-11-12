//! The no-secret copy of a collection every shareable export is written
//! from (8.1, `export::safe`; the contract's section A): the Postman
//! writer (`kludge http export`, the tab's `X` > Postman) and the curl
//! script read [`Safe`], never the stored collection.
//!
//! A value is secret when its key is `is_secret_key`, a var is flagged
//! secret, or a header is `is_secret_header`. Then:
//!
//! | Thing | Written as |
//! | --- | --- |
//! | `{{KEY}}` in any text | kept |
//! | a token preset `P` (any level) | Bearer `{{P_TOKEN}}` |
//! | a literal Bearer / Basic / Digest / NTLM password / API key / SigV4 secret + session | `{{KLUDGE_TOKEN}}` `{{KLUDGE_PASSWORD}}` `{{KLUDGE_API_KEY}}` `{{KLUDGE_AWS_SECRET}}` `{{KLUDGE_AWS_SESSION}}` (a value already `{{X}}` stays) |
//! | OAuth 2.0 | Bearer `{{KLUDGE_TOKEN}}` (no client secret, no password) |
//! | a literal secret header / query / form value | `{{<NAME>}}`, upper-snaked |
//! | a JSON body's secret fields (`mask_value`'s rule) | `{{<FIELD>}}`, upper-snaked |
//! | collection / folder / request vars, profile vars | secret: value `""` |
//! | a saved example's secret headers / JSON fields | `********` |
//! | scripts | kept |
//!
//! Every name whose value was left out is in [`Safe::secrets_omitted`];
//! the profile's vars go out only when the file reads them
//! ([`Safe::profile`]).

use std::collections::{BTreeMap, BTreeSet};

use kludge_storage::{MASK, is_secret_header, is_secret_key};
use serde_json::Value;

use crate::entries::{Entry, placeholders};
use crate::{Auth, AuthKind, BodyKind, Collection, KvPair, SavedRequest};

/// The safe copy and what was left out of it.
#[derive(Clone, Default)]
pub struct Safe {
    /// The collection, no secret value in it.
    pub collection: Collection,
    /// Its entries, the same rule applied (a secret var's value `""`).
    pub entries: Vec<Entry>,
    /// The profile's vars the file reads and the collection does not
    /// define, in name order: a secret one with `""`.
    pub profile: Vec<KvPair>,
    /// Every name whose value was left out (sorted, unique).
    pub secrets_omitted: BTreeSet<String>,
}

/// One profile var as the export reads it.
#[derive(Clone, Debug)]
pub struct ProfileVar {
    pub key: String,
    pub value: String,
    /// Flagged secret in the profile.
    pub secret: bool,
}

impl Safe {
    /// Every var name the file reads or defines (sorted, unique; `{{$x}}`
    /// dynamic vars are not vars).
    pub fn vars(&self) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = BTreeSet::new();
        let text = serde_json::to_string(&self.collection).unwrap_or_default();
        out.extend(placeholders(&text));
        for e in &self.entries {
            out.extend(e.vars.keys().cloned());
            out.extend(placeholders(&serde_json::to_string(e).unwrap_or_default()));
        }
        let c = &self.collection;
        out.extend(c.vars.iter().map(|v| v.key.clone()));
        for s in c.folder_settings.values() {
            out.extend(s.vars.iter().map(|v| v.key.clone()));
        }
        for r in &c.requests {
            out.extend(r.vars_pre.iter().map(|v| v.key.clone()));
        }
        out.extend(self.profile.iter().map(|v| v.key.clone()));
        out.retain(|k| !k.is_empty() && !k.starts_with('$'));
        out
    }

    /// The collection's vars with the profile's the file reads appended
    /// (a collection var of the same name stays) - what the Postman file's
    /// `variable` holds.
    pub fn with_profile_vars(&self) -> Collection {
        let mut c = self.collection.clone();
        for p in &self.profile {
            if !c.vars.iter().any(|v| v.key == p.key) {
                c.vars.push(p.clone());
            }
        }
        c
    }
}

/// `name` upper-snaked: every character outside `[A-Za-z0-9_]` as `_`,
/// letters upper-cased, a leading digit behind `_` (`X-Api-Key` ->
/// `X_API_KEY`).
pub fn upper_snake(name: &str) -> String {
    let mut out: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// Whether `v` holds nothing but `{{KEY}}`s (and an auth scheme word
/// before them, `Bearer {{T}}`): no literal value to leave out.
pub(crate) fn only_placeholders(v: &str) -> bool {
    if !v.contains("{{") {
        return false;
    }
    let mut rest = String::new();
    let mut s = v;
    while let Some(i) = s.find("{{") {
        rest.push_str(&s[..i]);
        match s[i..].find("}}") {
            Some(j) => s = &s[i + j + 2..],
            None => return false,
        }
    }
    rest.push_str(s);
    let rest = rest.trim();
    rest.is_empty()
        || ["bearer", "basic", "token", "digest"]
            .iter()
            .any(|w| rest.eq_ignore_ascii_case(w))
}

/// The safe copy of `c` with its `entries` and the profile's vars
/// (`profile`, in its order).
pub fn safe(c: &Collection, entries: &[Entry], profile: &[ProfileVar]) -> Safe {
    let mut out = Safe {
        collection: c.clone(),
        ..Safe::default()
    };
    let omitted = &mut out.secrets_omitted;
    let col = &mut out.collection;
    col.linked_path.clear();
    safe_auth(&mut col.auth, omitted);
    safe_headers(&mut col.headers, omitted);
    safe_vars(&mut col.vars, omitted);
    for s in col.folder_settings.values_mut() {
        safe_auth(&mut s.auth, omitted);
        safe_headers(&mut s.headers, omitted);
        safe_vars(&mut s.vars, omitted);
    }
    for r in &mut col.requests {
        safe_request(r, omitted);
    }
    for e in entries {
        out.entries.push(safe_entry(e, omitted));
    }
    // The profile's vars the file reads, unless the collection defines
    // them.
    let reads = {
        let tmp = Safe {
            collection: out.collection.clone(),
            entries: out.entries.clone(),
            ..Safe::default()
        };
        tmp.vars()
    };
    let defined: BTreeSet<&str> = out.collection.vars.iter().map(|v| v.key.as_str()).collect();
    let mut seen = BTreeSet::new();
    let mut prof: Vec<KvPair> = Vec::new();
    for p in profile {
        if p.key.is_empty()
            || !reads.contains(&p.key)
            || defined.contains(p.key.as_str())
            || !seen.insert(p.key.clone())
        {
            continue;
        }
        let secret = (p.secret || is_secret_key(&p.key)) && !p.value.is_empty();
        if secret {
            out.secrets_omitted.insert(p.key.clone());
        }
        prof.push(crate::import::kv(
            &p.key,
            if secret { "" } else { &p.value },
            true,
        ));
    }
    prof.sort_by(|a, b| a.key.cmp(&b.key));
    out.profile = prof;
    out
}

/// A request's auth, headers, query, body, vars, URL and examples.
fn safe_request(r: &mut SavedRequest, omitted: &mut BTreeSet<String>) {
    safe_auth(&mut r.auth, omitted);
    safe_headers(&mut r.headers, omitted);
    safe_rows(&mut r.params, omitted);
    safe_rows(&mut r.body_form, omitted);
    for m in r.body_multipart.iter_mut().filter(|m| !m.is_file) {
        if is_secret_key(&m.name) && !m.value.is_empty() && !only_placeholders(&m.value) {
            let n = upper_snake(&m.name);
            m.value = format!("{{{{{n}}}}}");
            omitted.insert(n);
        }
    }
    r.url = safe_userinfo(&r.url, omitted);
    match r.body_kind {
        BodyKind::Json | BodyKind::Raw => r.body = safe_body(&r.body, omitted),
        BodyKind::GraphQL => r.body_variables = safe_body(&r.body_variables, omitted),
        _ => {}
    }
    safe_vars(&mut r.vars_pre, omitted);
    for e in &mut r.examples {
        for (k, v) in &mut e.headers {
            if is_secret_header(k, v) {
                *v = MASK.to_string();
            }
        }
        if let kludge_storage::Shown::Json(v) =
            kludge_storage::mask_value("", e.body.as_bytes()).shown
            && let Ok(orig) = serde_json::from_str::<Value>(&e.body)
            && orig != v
        {
            e.body = serde_json::to_string_pretty(&v).unwrap_or_default();
        }
    }
}

/// An entry's secret vars emptied, secret headers and body fields as
/// placeholders.
fn safe_entry(e: &Entry, omitted: &mut BTreeSet<String>) -> Entry {
    let mut e = e.clone();
    for (k, v) in e.vars.iter_mut() {
        if is_secret_key(k) && !v.is_empty() && !only_placeholders(v) {
            v.clear();
            omitted.insert(k.clone());
        }
    }
    for (k, v) in e.headers.iter_mut() {
        if is_secret_header(k, v) && !only_placeholders(v) {
            let n = upper_snake(k);
            *v = format!("{{{{{n}}}}}");
            omitted.insert(n);
        }
    }
    if let Some(b) = &e.body {
        e.body = Some(safe_body(b, omitted));
    }
    e
}

/// `{{NAME}}` for a placeholder name.
fn ph(name: &str) -> String {
    format!("{{{{{name}}}}}")
}

/// One literal secret replaced by placeholder `name` (kept when empty or
/// already only placeholders).
fn put_ph(v: &mut String, name: &str, omitted: &mut BTreeSet<String>) {
    if v.trim().is_empty() || only_placeholders(v) {
        return;
    }
    *v = ph(name);
    omitted.insert(name.to_string());
}

/// The auth rule (module doc).
fn safe_auth(a: &mut Auth, omitted: &mut BTreeSet<String>) {
    if !a.preset.trim().is_empty() {
        let n = format!("{}_TOKEN", upper_snake(&a.preset));
        *a = Auth {
            kind: AuthKind::Bearer,
            bearer_token: ph(&n),
            ..Auth::default()
        };
        omitted.insert(n);
        return;
    }
    match a.kind {
        AuthKind::None | AuthKind::Inherit => {}
        AuthKind::Bearer => put_ph(&mut a.bearer_token, "KLUDGE_TOKEN", omitted),
        AuthKind::Basic | AuthKind::Digest | AuthKind::Ntlm => {
            put_ph(&mut a.basic_password, "KLUDGE_PASSWORD", omitted)
        }
        AuthKind::ApiKey => put_ph(&mut a.api_key_value, "KLUDGE_API_KEY", omitted),
        AuthKind::AwsV4 => {
            put_ph(&mut a.aws_secret_access_key, "KLUDGE_AWS_SECRET", omitted);
            put_ph(&mut a.aws_session_token, "KLUDGE_AWS_SESSION", omitted);
        }
        AuthKind::OAuth2 => {
            *a = Auth {
                kind: AuthKind::Bearer,
                bearer_token: ph("KLUDGE_TOKEN"),
                ..Auth::default()
            };
            omitted.insert("KLUDGE_TOKEN".into());
        }
    }
}

/// Secret headers' literal values as `{{NAME}}`.
fn safe_headers(rows: &mut [KvPair], omitted: &mut BTreeSet<String>) {
    for h in rows.iter_mut() {
        if is_secret_header(&h.key, &h.value) {
            let n = upper_snake(&h.key);
            put_ph(&mut h.value, &n, omitted);
        }
    }
}

/// Query / form rows with a secret name: their literal value as
/// `{{NAME}}`.
fn safe_rows(rows: &mut [KvPair], omitted: &mut BTreeSet<String>) {
    for p in rows.iter_mut() {
        let key = p.key.trim_start_matches(':');
        if (p.secret || is_secret_key(key)) && !p.value.is_empty() {
            let n = upper_snake(key);
            put_ph(&mut p.value, &n, omitted);
        }
    }
}

/// Vars: a secret one's value `""`.
fn safe_vars(rows: &mut [KvPair], omitted: &mut BTreeSet<String>) {
    for p in rows.iter_mut() {
        if (p.secret || is_secret_key(&p.key))
            && !p.value.is_empty()
            && !only_placeholders(&p.value)
        {
            p.value.clear();
            omitted.insert(p.key.clone());
        }
    }
}

/// A URL's `user:password@` password as `{{KLUDGE_PASSWORD}}`.
fn safe_userinfo(url: &str, omitted: &mut BTreeSet<String>) -> String {
    let Some(i) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[i + 3..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some(at) = rest[..end].rfind('@') else {
        return url.to_string();
    };
    match rest[..at].split_once(':') {
        Some((user, pass)) if !pass.is_empty() && !only_placeholders(pass) => {
            omitted.insert("KLUDGE_PASSWORD".into());
            format!(
                "{}{user}:{{{{KLUDGE_PASSWORD}}}}{}",
                &url[..i + 3],
                &rest[at..]
            )
        }
        _ => url.to_string(),
    }
}

/// A body's secret JSON fields (`mask_value`'s rule) as `{{FIELD}}`, the
/// layout kept; a body that is not JSON (a `{{KEY}}` in it) by the field
/// names (`is_secret_key`); any other text through `mask_text`.
pub(crate) fn safe_body(body: &str, omitted: &mut BTreeSet<String>) -> String {
    if body.trim().is_empty() {
        return body.to_string();
    }
    if let Ok(orig) = serde_json::from_str::<Value>(body) {
        let m = kludge_storage::mask_value("", body.as_bytes());
        let kludge_storage::Shown::Json(masked) = m.shown else {
            return body.to_string();
        };
        if !m.masked {
            return body.to_string();
        }
        let mut hidden: Vec<(String, String)> = Vec::new();
        hidden_pairs(&orig, &masked, "", &mut hidden);
        let mut out = body.to_string();
        for (key, value) in hidden {
            if only_placeholders(&value) {
                continue;
            }
            let n = upper_snake(&key);
            let enc = serde_json::to_string(&value).unwrap_or_default();
            if let Some(next) =
                crate::headless::replace_json_values(&out, &enc, &format!("\"{}\"", ph(&n)))
            {
                out = next;
                omitted.insert(n);
            }
        }
        return out;
    }
    let t = body.trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        return json_like_fields(body, omitted);
    }
    let (masked, any) = kludge_storage::mask_text(body);
    if any { masked } else { body.to_string() }
}

/// `(key, string)` of every string `mask_value` hid, with the nearest
/// object key it sits under.
fn hidden_pairs(orig: &Value, masked: &Value, key: &str, out: &mut Vec<(String, String)>) {
    match (orig, masked) {
        (Value::String(a), Value::String(b)) if b == MASK && a != MASK => {
            out.push((key.to_string(), a.clone()))
        }
        (Value::Array(a), Value::Array(b)) => {
            for (x, y) in a.iter().zip(b) {
                hidden_pairs(x, y, key, out);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            // A var-shaped `{key, value}` row is named by its `key`.
            let row_key = a.get("key").and_then(Value::as_str);
            for (k, x) in a {
                if let Some(y) = b.get(k) {
                    let name = match (k.as_str(), row_key) {
                        ("value", Some(rk)) => rk,
                        _ => k.as_str(),
                    };
                    hidden_pairs(x, y, name, out);
                }
            }
        }
        _ => {}
    }
}

/// `"key": "value"` pairs of JSON-looking text that does not parse (a
/// `{{KEY}}` outside quotes): a secret key's literal value as
/// `{{KEY}}`.
fn json_like_fields(body: &str, omitted: &mut BTreeSet<String>) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#""((?:[^"\\]|\\.)*)"(\s*:\s*)"((?:[^"\\]|\\.)*)""#).expect("pair regex")
    });
    re.replace_all(body, |c: &regex::Captures| {
        let (key, sep, value) = (&c[1], &c[2], &c[3]);
        if is_secret_key(key) && !value.is_empty() && !only_placeholders(value) {
            let n = upper_snake(key);
            omitted.insert(n.clone());
            format!("\"{key}\"{sep}\"{}\"", ph(&n))
        } else {
            c[0].to_string()
        }
    })
    .into_owned()
}

/// The non-secret vars of `e` (the ones substituted literally into its
/// request), as a `{{KEY}}` map.
pub(crate) fn plain_vars(e: &Entry) -> BTreeMap<String, String> {
    e.vars
        .iter()
        .filter(|(k, v)| !(is_secret_key(k) && !v.is_empty()) && !v.is_empty())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `r` with entry `e` applied (its body, its headers) and its plain vars
/// substituted into the URL, query, headers and body - the request the
/// entry sends.
pub(crate) fn applied(r: &SavedRequest, e: &Entry) -> SavedRequest {
    let mut out = r.clone();
    e.apply_to(&mut out);
    let vars = plain_vars(e);
    let sub = |s: &mut String| *s = crate::apply_vars(s, &vars);
    sub(&mut out.url);
    for p in out
        .params
        .iter_mut()
        .chain(out.headers.iter_mut())
        .chain(out.body_form.iter_mut())
    {
        sub(&mut p.value);
    }
    for m in &mut out.body_multipart {
        sub(&mut m.value);
    }
    sub(&mut out.body);
    sub(&mut out.body_variables);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_placeholders() {
        assert_eq!(upper_snake("X-Api-Key"), "X_API_KEY");
        assert_eq!(upper_snake("1x"), "_1X");
        assert!(only_placeholders("{{A}}"));
        assert!(only_placeholders("Bearer {{T}}"));
        assert!(only_placeholders("{{A}}{{B}}"));
        assert!(!only_placeholders("x{{A}}"));
        assert!(!only_placeholders("abc"));
    }

    /// A JSON body's secret field becomes `{{FIELD}}` in place; a body
    /// with a `{{KEY}}` outside quotes by its field names; a form-ish text
    /// through `mask_text`.
    #[test]
    fn bodies_lose_their_secret_fields_in_place() {
        let mut om = BTreeSet::new();
        let b = "{\n  \"user\": \"me\",\n  \"password\": \"hunter2\"\n}";
        assert_eq!(
            safe_body(b, &mut om),
            "{\n  \"user\": \"me\",\n  \"password\": \"{{PASSWORD}}\"\n}"
        );
        let b = "{\"id\": {{ID}}, \"api_key\": \"k-1\"}";
        assert_eq!(
            safe_body(b, &mut om),
            "{\"id\": {{ID}}, \"api_key\": \"{{API_KEY}}\"}"
        );
        let b = "{\"rows\": [{\"key\": \"Authorization\", \"value\": \"Bearer zz-9\"}]}";
        let out = safe_body(b, &mut om);
        assert!(
            !out.contains("zz-9") && out.contains("{{AUTHORIZATION}}"),
            "{out}"
        );
        assert!(!safe_body("user=me&password=pw-7", &mut om).contains("pw-7"));
        assert_eq!(
            om.into_iter().collect::<Vec<_>>(),
            ["API_KEY", "AUTHORIZATION", "PASSWORD"]
        );
    }
}
