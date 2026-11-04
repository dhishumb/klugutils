//! The one masking rule for a stored value shown to a person: `kludge db
//! rows` / `kludge db get` (kludge-core) and the DB view's Detail
//! (kludge-tab-db) both call [`mask_value`], so the CLI and the view
//! never drift. It lives here because both depend on this crate and the
//! slim build (no addon tabs) has the `db` verbs too.
//!
//! What it hides (each replaced by [`MASK`]):
//!
//! - every string of a [`MASKED_TABLES`] table's value, at any depth - the
//!   JSON keeps its shape (keys, numbers, booleans, null); a value that is
//!   not JSON is [`MASK`] whole;
//! - in any JSON value of any table, every object shaped like a var - a
//!   string `key` and a string `value` (an optional `secret` flag): a
//!   profile's vars, an HTTP request's headers and params - by the
//!   `profile show` rule ([`kludge_profiles::is_masked_var`]: flagged
//!   secret or [`is_secret_key`], an empty value hiding nothing), so an
//!   `X-Api-Key` header is masked and `Accept` is not;
//! - in any JSON value of any table, a non-empty string under an object
//!   key that [`is_secret_key`] (`password`, `api_key`, `token`...), or in
//!   an array under one;
//! - in [`ENV_PROFILES_TABLE`], every non-empty cookie value
//!   (`cookies[*].value`: a session cookie is a credential); its name,
//!   domain and path show.
//!
//! [`Masked::masked`] says whether anything was replaced. There is no
//! encryption at rest in kludge (the Vault token lives in memory only), so
//! there is no encrypted form to tell apart.

use serde_json::Value;

use kludge_profiles::is_masked_var;

use crate::{ENV_PROFILES_TABLE, MASK, MASKED_TABLES, is_secret_key};

/// A stored value, decoded for showing.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// It parses as JSON.
    Json(Value),
    /// UTF-8 text without a NUL, as it is.
    Text(String),
    /// Anything else: its length in bytes.
    Binary(usize),
}

impl Shown {
    /// Pretty JSON (2 spaces), the text as it is, or `(binary, N bytes)`.
    pub fn pretty(&self) -> String {
        match self {
            Shown::Json(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
            Shown::Text(t) => t.clone(),
            Shown::Binary(n) => format!("(binary, {n} bytes)"),
        }
    }

    /// On one line: compact JSON, the text with its whitespace runs as one
    /// space (other control characters as `?`), or `(binary, N bytes)`.
    pub fn one_line(&self) -> String {
        let s = match self {
            Shown::Json(v) => serde_json::to_string(v).unwrap_or_default(),
            Shown::Text(t) => t.clone(),
            Shown::Binary(_) => return self.pretty(),
        };
        let mut out = String::with_capacity(s.len());
        let mut space = false;
        for c in s.chars() {
            if c.is_whitespace() {
                space = true;
                continue;
            }
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(if c.is_control() { '?' } else { c });
        }
        out
    }
}

/// [`mask_value`]'s answer: what to show, and whether anything in it was
/// replaced by [`MASK`].
#[derive(Clone, Debug, PartialEq)]
pub struct Masked {
    pub shown: Shown,
    pub masked: bool,
}

/// `value` decoded as it is, nothing hidden: JSON, else text, else binary
/// (`kludge db get --reveal`, the DB view's `r`).
pub fn shown_value(value: &[u8]) -> Shown {
    if let Ok(v) = serde_json::from_slice::<Value>(value) {
        return Shown::Json(v);
    }
    match std::str::from_utf8(value) {
        Ok(t) if !t.contains('\0') => Shown::Text(t.to_string()),
        _ => Shown::Binary(value.len()),
    }
}

/// `value` (a row of `table`) decoded with its secrets replaced by
/// [`MASK`] - the rule in the module doc.
pub fn mask_value(table: &str, value: &[u8]) -> Masked {
    let shown = shown_value(value);
    if MASKED_TABLES.contains(&table) {
        return match shown {
            Shown::Json(mut v) => {
                let masked = mask_every_string(&mut v);
                Masked {
                    shown: Shown::Json(v),
                    masked,
                }
            }
            _ => Masked {
                shown: Shown::Text(MASK.to_string()),
                masked: true,
            },
        };
    }
    match shown {
        Shown::Json(mut v) => {
            let mut masked = false;
            if table == ENV_PROFILES_TABLE {
                masked |= mask_cookies(&mut v);
            }
            masked |= mask_secret_keys(&mut v);
            Masked {
                shown: Shown::Json(v),
                masked,
            }
        }
        shown => Masked {
            shown,
            masked: false,
        },
    }
}

/// Every string in `v` (at any depth) becomes [`MASK`]; whether one did.
fn mask_every_string(v: &mut Value) -> bool {
    match v {
        Value::String(s) => {
            *s = MASK.to_string();
            true
        }
        Value::Array(a) => a.iter_mut().fold(false, |m, c| mask_every_string(c) | m),
        Value::Object(o) => o.values_mut().fold(false, |m, c| mask_every_string(c) | m),
        _ => false,
    }
}

/// A stored profile's cookie jar (`cookies`, the HTTP tab's
/// `StoredCookie`s): every non-empty `value` becomes [`MASK`].
fn mask_cookies(v: &mut Value) -> bool {
    let Some(Value::Array(cookies)) = v.get_mut("cookies") else {
        return false;
    };
    let mut masked = false;
    for c in cookies.iter_mut() {
        if let Some(value) = c.get_mut("value") {
            masked |= mask_nonempty_string(value);
        }
    }
    masked
}

/// Header names whose value is a credential whatever
/// [`is_secret_key`] says (it is the profile-var rule, and an
/// `Authorization` var name is not one): a var-shaped object with one of
/// these keys, any case, is masked like a flagged var.
const CREDENTIAL_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
];

/// At any depth: an object shaped like a var (string `key` and `value`,
/// optional `secret`) gets [`is_masked_var`]'s rule on its `value`; a
/// non-empty string under an object key [`is_secret_key`] calls secret
/// (directly, or in an array there) becomes [`MASK`].
fn mask_secret_keys(v: &mut Value) -> bool {
    let mut masked = false;
    match v {
        Value::Array(a) => {
            for c in a {
                masked |= mask_secret_keys(c);
            }
        }
        Value::Object(o) => {
            if let (Some(Value::String(key)), Some(Value::String(value))) =
                (o.get("key"), o.get("value"))
            {
                let secret = o.get("secret").and_then(Value::as_bool).unwrap_or(false)
                    || CREDENTIAL_HEADERS
                        .iter()
                        .any(|h| key.eq_ignore_ascii_case(h));
                if value != MASK && is_masked_var(key, value, secret) {
                    o.insert("value".into(), Value::String(MASK.to_string()));
                    masked = true;
                }
            }
            for (k, c) in o.iter_mut() {
                if is_secret_key(k) {
                    masked |= mask_nonempty_string(c);
                    if let Value::Array(a) = c {
                        for e in a.iter_mut() {
                            masked |= mask_nonempty_string(e);
                        }
                    }
                }
                masked |= mask_secret_keys(c);
            }
        }
        _ => {}
    }
    masked
}

fn mask_nonempty_string(v: &mut Value) -> bool {
    match v {
        Value::String(s) if !s.is_empty() && s != MASK => {
            *s = MASK.to_string();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn json_of(m: &Masked) -> &Value {
        match &m.shown {
            Shown::Json(v) => v,
            other => panic!("not JSON: {other:?}"),
        }
    }

    /// A masked table keeps its shape with every string hidden.
    #[test]
    fn a_masked_table_hides_every_string() {
        let raw =
            br#"{"access_token":"at-SECRET","n":3,"ok":true,"z":null,"a":["x-SECRET",{"b":""}]}"#;
        let m = mask_value(crate::HTTP_OAUTH_TOKENS_TABLE, raw);
        assert!(m.masked);
        assert_eq!(
            json_of(&m),
            &json!({"access_token": MASK, "n": 3, "ok": true, "z": null, "a": [MASK, {"b": MASK}]})
        );
        let m = mask_value(crate::CLOUD_CREDS_TABLE, b"plain-SECRET");
        assert_eq!(m.shown, Shown::Text(MASK.into()));
        assert!(m.masked);
        // No string: nothing replaced.
        assert!(!mask_value(crate::CLOUD_VALKEY_TABLE, br#"{"marker":1}"#).masked);
    }

    /// `env/profiles`: the `profile show` rule per var; an empty secret
    /// and a plain var show; any other key holding a secret too.
    #[test]
    fn profile_vars_follow_the_profile_show_rule() {
        let raw = json!({
            "name": "dev",
            "vars": [
                {"key": "BASE_URL", "value": "http://x", "secret": false},
                {"key": "PIN", "value": "pin-SECRET", "secret": true},
                {"key": "EMPTY_TOKEN", "value": "", "secret": true},
            ],
            "env": [{"key": "API_TOKEN", "value": "tok-SECRET", "secret": false}],
            "cookies": [],
        })
        .to_string();
        let m = mask_value(ENV_PROFILES_TABLE, raw.as_bytes());
        assert!(m.masked);
        let v = json_of(&m);
        assert_eq!(v["vars"][0]["value"], "http://x");
        assert_eq!(v["vars"][1]["value"], MASK);
        assert_eq!(v["vars"][2]["value"], "");
        assert_eq!(v["env"][0]["value"], MASK);
        assert!(!m.shown.pretty().contains("SECRET"));
        // Plain vars only: nothing masked.
        let plain = br#"{"name":"qa","vars":[{"key":"HOST","value":"h"}],"env":[]}"#;
        assert!(!mask_value(ENV_PROFILES_TABLE, plain).masked);
    }

    /// A profile's cookie: its value masked, its name / domain / path
    /// shown; an empty value hides nothing.
    #[test]
    fn profile_cookie_values_are_masked() {
        let raw = json!({
            "name": "dev",
            "vars": [],
            "env": [],
            "cookies": [
                {"name": "session", "value": "ck-SECRET", "domain": "api.example", "path": "/"},
                {"name": "empty", "value": "", "domain": "api.example", "path": "/"},
            ],
        })
        .to_string();
        let m = mask_value(ENV_PROFILES_TABLE, raw.as_bytes());
        assert!(m.masked);
        let v = json_of(&m);
        assert_eq!(v["cookies"][0]["value"], MASK);
        assert_eq!(v["cookies"][0]["name"], "session");
        assert_eq!(v["cookies"][0]["domain"], "api.example");
        assert_eq!(v["cookies"][0]["path"], "/");
        assert_eq!(v["cookies"][1]["value"], "");
        // Only the profile table's jar: elsewhere a `cookies` list is data.
        let other = mask_value("t", raw.as_bytes());
        assert!(!other.masked);
    }

    /// Any `{key, value}` object (an HTTP request's headers / params) by
    /// the var rule: `X-Api-Key` masked, `Accept` not, a flagged one
    /// masked whatever its key.
    #[test]
    fn var_shaped_objects_follow_the_var_rule() {
        let raw = json!({
            "name": "get users",
            "headers": [
                {"key": "X-Api-Key", "value": "hk-SECRET", "enabled": true},
                {"key": "Accept", "value": "application/json", "enabled": true},
                {"key": "Authorization", "value": "Bearer {{TOKEN}}", "enabled": true},
            ],
            "params": [
                {"key": "api_key", "value": "pk-SECRET", "enabled": true},
                {"key": "page", "value": "2", "enabled": true},
                {"key": "pin", "value": "fl-SECRET", "secret": true},
            ],
        })
        .to_string();
        let m = mask_value("http/collections", raw.as_bytes());
        assert!(m.masked);
        let v = json_of(&m);
        assert_eq!(v["headers"][0]["value"], MASK);
        assert_eq!(v["headers"][0]["key"], "X-Api-Key");
        assert_eq!(v["headers"][1]["value"], "application/json");
        // `is_secret_key("Authorization")` is false, but the header is a
        // credential: masked by `CREDENTIAL_HEADERS`.
        assert!(!is_secret_key("Authorization"));
        assert_eq!(v["headers"][2]["value"], MASK);
        assert_eq!(v["headers"][2]["key"], "Authorization");
        let cookie = mask_value("t", br#"[{"key":"cookie","value":"sid=1"}]"#);
        assert!(cookie.masked);
        assert_eq!(v["params"][0]["value"], MASK);
        assert_eq!(v["params"][1]["value"], "2");
        assert_eq!(v["params"][2]["value"], MASK);
        assert!(!m.shown.pretty().contains("SECRET"));
        assert!(!mask_value("t", br#"[{"key":"Accept","value":"x"}]"#).masked);
    }

    /// Any table: a string under a secret-looking key, at any depth.
    #[test]
    fn secret_keys_are_masked_anywhere() {
        let raw = br#"{"user":"me","auth":{"password":"pw-SECRET","token_url":"http://t"},"api_keys":["k-SECRET"],"list":[{"client_secret":"cs-SECRET","password":""}]}"#;
        let m = mask_value("http/collections", raw);
        assert!(m.masked);
        let v = json_of(&m);
        assert_eq!(v["user"], "me");
        assert_eq!(v["auth"]["password"], MASK);
        assert_eq!(v["auth"]["token_url"], "http://t", "a token's location");
        assert_eq!(v["api_keys"][0], MASK);
        assert_eq!(v["list"][0]["client_secret"], MASK);
        assert_eq!(v["list"][0]["password"], "", "empty hides nothing");
        let m = mask_value("t", br#"{"name":"x"}"#);
        assert!(!m.masked);
        assert_eq!(mask_value("t", b"text").shown, Shown::Text("text".into()));
        assert_eq!(mask_value("t", &[0xff, 0, 1]).shown, Shown::Binary(3));
    }

    #[test]
    fn one_line_collapses_whitespace() {
        let s = Shown::Text("  a\n\n b\tc \u{1b}x ".into());
        assert_eq!(s.one_line(), "a b c ?x");
        assert_eq!(
            Shown::Json(json!({"a": [1, 2]})).one_line(),
            r#"{"a":[1,2]}"#
        );
        assert_eq!(Shown::Binary(4).one_line(), "(binary, 4 bytes)");
    }
}
