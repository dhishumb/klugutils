//! A collection as a POSIX `sh` script of curl commands (8.1, `kludge
//! http export --format curl`), written from the safe copy
//! ([`super::safe::Safe`]): no secret value, `{{KEY}}` as `${KEY}`.
//!
//! ```sh
//! #!/bin/sh
//! # kludge http export: flows (curl), 2026-11-12 20:15 UTC
//! # Needs: BASE FLOW_ID JWT_TOKEN
//! # flow-id -> flow_id          (a name sh cannot hold, renamed)
//! set -eu
//!
//! [ -n "${BASE+x}" ] || BASE='https://api.example.com'
//!
//! # flows/executeFlow
//! curl -sS -X POST "${BASE}/executeFlow/${FLOW_ID}" \
//!   -H 'Authorization: Bearer '"${JWT_TOKEN}" \
//!   -H 'Content-Type: application/json' \
//!   --data-raw '{"a": 1}'
//!
//! # flows/executeFlow - entry nightly
//! curl -sS -X POST "${BASE}/executeFlow/1234" \
//!   ...
//! ```
//!
//! Tree order; a `# <collection>/<folder>/<name>` comment above each
//! request, then one block per entry that applies to it (its plain vars
//! substituted, its body, its headers). `Needs:` names every variable the
//! script reads; the ones with a known, non-secret value (the
//! collection's, its folders', the profile's) get a default line the
//! caller's environment overrides. Values are single-quoted (`'` as
//! `'\''`) with the variables outside the quotes (the URL is
//! double-quoted when it can be); `{{$uuid}}` / `$guid` / `$randomUUID`
//! -> `$(uuidgen)`, `{{$timestamp}}` -> `$(date +%s)`, any other
//! `{{$x}}` a `# unsupported: {{$x}}` comment. Form bodies are
//! `--data-urlencode` per field, multipart `-F`, GraphQL its JSON body;
//! Digest / NTLM / SigV4 `--digest -u` / `--ntlm -u` / `--aws-sigv4`.

use std::collections::{BTreeMap, BTreeSet};

use kludge_storage::is_secret_key;

use super::safe::Safe;
use crate::{ApiKeyLocation, AuthKind, BodyKind, Collection, KvPair, SavedRequest};

/// The script and the variable names it reads (as the script spells
/// them).
pub struct Script {
    pub text: String,
    /// Every variable the script reads or defines (sorted, unique).
    pub vars: BTreeSet<String>,
    /// The secret names left out, as the script spells them.
    pub secrets_omitted: BTreeSet<String>,
    pub requests: usize,
}

/// A name sh can hold: every character outside `[A-Za-z0-9_]` as `_`, a
/// leading digit too.
pub fn sh_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .enumerate()
        .map(|(i, c)| {
            if c.is_ascii_alphabetic() || c == '_' || (i > 0 && c.is_ascii_digit()) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        out.push('_');
    }
    out
}

/// What writing one word met: the variables read, the names renamed and
/// the dynamic vars sh has no stand-in for.
#[derive(Default)]
struct Seen {
    vars: BTreeSet<String>,
    renamed: BTreeMap<String, String>,
    unsupported: Vec<String>,
}

enum Piece<'a> {
    Lit(&'a str),
    Var(String),
    /// `$(uuidgen)` and the like.
    Cmd(&'static str),
}

/// `text` cut into literal text, `${VAR}`s and commands.
fn pieces<'a>(text: &'a str, seen: &mut Seen) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let Some(j) = rest[i + 2..].find("}}") else {
            break;
        };
        let name = rest[i + 2..i + 2 + j].trim();
        let whole = &rest[i..i + 2 + j + 2];
        if i > 0 {
            out.push(Piece::Lit(&rest[..i]));
        }
        match name {
            "$uuid" | "$guid" | "$randomUUID" => out.push(Piece::Cmd("$(uuidgen)")),
            "$timestamp" => out.push(Piece::Cmd("$(date +%s)")),
            n if n.starts_with('$') => {
                if !seen.unsupported.iter().any(|u| u == whole) {
                    seen.unsupported.push(whole.to_string());
                }
                out.push(Piece::Lit(whole));
            }
            "" => out.push(Piece::Lit(whole)),
            n => {
                let s = sh_name(n);
                if s != n {
                    seen.renamed.insert(n.to_string(), s.clone());
                }
                seen.vars.insert(s.clone());
                out.push(Piece::Var(s));
            }
        }
        rest = &rest[i + 2 + j + 2..];
    }
    if !rest.is_empty() {
        out.push(Piece::Lit(rest));
    }
    out
}

/// `s` single-quoted (`'` as `'\''`).
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// One shell word: literals single-quoted, variables and commands
/// double-quoted outside them; `''` for empty text.
fn word(text: &str, seen: &mut Seen) -> String {
    let ps = pieces(text, seen);
    if ps.is_empty() {
        return "''".into();
    }
    ps.iter()
        .map(|p| match p {
            Piece::Lit(l) => quote(l),
            Piece::Var(v) => format!("\"${{{v}}}\""),
            Piece::Cmd(c) => format!("\"{c}\""),
        })
        .collect()
}

/// The URL as one double-quoted word when its literal text can sit in
/// double quotes (no `"` `$` `` ` `` `\` `!`), else [`word`].
fn url_word(text: &str, seen: &mut Seen) -> String {
    let ps = pieces(text, seen);
    let plain = ps.iter().all(|p| match p {
        Piece::Lit(l) => !l.contains(['"', '$', '`', '\\', '!']),
        _ => true,
    });
    if !plain {
        return word(text, seen);
    }
    let mut out = String::from("\"");
    for p in &ps {
        match p {
            Piece::Lit(l) => out.push_str(l),
            Piece::Var(v) => out.push_str(&format!("${{{v}}}")),
            Piece::Cmd(c) => out.push_str(c),
        }
    }
    out.push('"');
    out
}

/// The script for `safe`, dated `now` (Unix seconds).
pub fn write(safe: &Safe, now: i64) -> Script {
    let c = &safe.collection;
    let mut seen = Seen::default();
    let mut blocks: Vec<String> = Vec::new();
    let mut requests = 0;
    for i in crate::runner::requests_in_order(c, "") {
        let r = &c.requests[i];
        if r.method.eq_ignore_ascii_case("WS") {
            continue;
        }
        requests += 1;
        let path = format!("{}/{}", c.name, crate::headless::request_rel(r));
        blocks.push(block(c, r, &path, &mut seen));
        for e in safe.entries.iter().filter(|e| e.applies_to(r, &path)) {
            let applied = super::safe::applied(r, e);
            blocks.push(block(
                c,
                &applied,
                &format!("{path} - entry {}", e.name),
                &mut seen,
            ));
        }
    }
    // Defaults: the collection's, its folders' and the profile's
    // non-secret values, for the vars the script reads.
    let mut known: BTreeMap<String, String> = BTreeMap::new();
    let mut put = |rows: &[KvPair]| {
        for v in rows.iter().filter(|v| v.enabled && !v.key.is_empty()) {
            if v.secret || (is_secret_key(&v.key) && !v.value.is_empty()) || v.value.is_empty() {
                continue;
            }
            known.insert(sh_name(&v.key), v.value.clone());
        }
    };
    put(&c.vars);
    for s in c.folder_settings.values() {
        put(&s.vars);
    }
    put(&safe.profile);
    let mut defaults: Vec<(String, String)> = known
        .into_iter()
        .filter(|(k, _)| seen.vars.contains(k))
        .collect();
    // Plain values first, so one that reads another finds it set.
    defaults.sort_by_key(|(_, v)| v.contains("{{"));
    let mut default_lines = Vec::new();
    for (k, v) in &defaults {
        let w = word(v, &mut seen);
        default_lines.push(format!("[ -n \"${{{k}+x}}\" ] || {k}={w}"));
    }
    let (days, rem) = (now.div_euclid(86_400), now.rem_euclid(86_400));
    let (y, m, d) = kludge_sigv4::civil_from_days(days);
    let mut text = format!(
        "#!/bin/sh\n# kludge http export: {} (curl), {y:04}-{m:02}-{d:02} {:02}:{:02} UTC\n",
        one_line(&c.name),
        rem / 3600,
        rem % 3600 / 60
    );
    let needs: Vec<&str> = seen.vars.iter().map(String::as_str).collect();
    text.push_str(&format!(
        "# Needs: {}\n",
        if needs.is_empty() {
            "nothing".to_string()
        } else {
            needs.join(" ")
        }
    ));
    for (from, to) in &seen.renamed {
        let lhs = format!("{} -> {to}", one_line(from));
        text.push_str(&format!("# {lhs:<26} (a name sh cannot hold, renamed)\n"));
    }
    text.push_str("set -eu\n");
    if !default_lines.is_empty() {
        text.push('\n');
        for l in &default_lines {
            text.push_str(l);
            text.push('\n');
        }
    }
    for b in &blocks {
        text.push('\n');
        text.push_str(b);
    }
    let secrets_omitted = safe.secrets_omitted.iter().map(|s| sh_name(s)).collect();
    Script {
        text,
        vars: seen.vars,
        secrets_omitted,
        requests,
    }
}

/// A comment's text on one line.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// One request's curl command, headed `# <title>`.
fn block(c: &Collection, r: &SavedRequest, title: &str, seen: &mut Seen) -> String {
    let before = seen.unsupported.len();
    let (headers, auth) = crate::inherit::effective(Some(c), &r.folder, &r.headers, &r.auth);
    // The request's own vars (`vars:pre-request`), substituted.
    let own: BTreeMap<String, String> = r
        .vars_pre
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty() && !p.value.is_empty())
        .map(|p| (p.key.clone(), p.value.clone()))
        .collect();
    let sub = |s: &str| crate::apply_vars(s, &own);
    let (url, params) = crate::resolve_path_params(r.url.trim(), &r.params);
    let mut url = sub(&url);
    let mut query: Vec<String> = params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| format!("{}={}", p.key, sub(&p.value)))
        .collect();
    if auth.kind == AuthKind::ApiKey && auth.api_key_in == ApiKeyLocation::Query {
        query.push(format!(
            "{}={}",
            auth.api_key_name,
            sub(&auth.api_key_value)
        ));
    }
    if !query.is_empty() {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&query.join("&"));
    }
    let method = if r.body_kind == BodyKind::GraphQL {
        "POST".to_string()
    } else {
        r.method.to_ascii_uppercase()
    };
    let mut args: Vec<String> = vec![format!("curl -sS -X {method} {}", url_word(&url, seen))];
    // Auth.
    let drops_authorization = matches!(
        auth.kind,
        AuthKind::Bearer | AuthKind::Basic | AuthKind::Digest | AuthKind::Ntlm | AuthKind::AwsV4
    );
    match auth.kind {
        AuthKind::Bearer => args.push(format!(
            "-H {}",
            word(
                &format!("Authorization: Bearer {}", sub(&auth.bearer_token)),
                seen
            )
        )),
        AuthKind::Basic | AuthKind::Digest | AuthKind::Ntlm => {
            let user = if auth.kind == AuthKind::Ntlm && !auth.ntlm_domain.is_empty() {
                format!("{}\\{}", auth.ntlm_domain, auth.basic_username)
            } else {
                auth.basic_username.clone()
            };
            let flag = match auth.kind {
                AuthKind::Digest => "--digest -u",
                AuthKind::Ntlm => "--ntlm -u",
                _ => "-u",
            };
            args.push(format!(
                "{flag} {}",
                word(&sub(&format!("{user}:{}", auth.basic_password)), seen)
            ));
        }
        AuthKind::ApiKey if auth.api_key_in == ApiKeyLocation::Header => args.push(format!(
            "-H {}",
            word(
                &sub(&format!("{}: {}", auth.api_key_name, auth.api_key_value)),
                seen
            )
        )),
        AuthKind::AwsV4 => {
            args.push(format!(
                "--aws-sigv4 {}",
                word(
                    &sub(&format!("aws:amz:{}:{}", auth.aws_region, auth.aws_service)),
                    seen
                )
            ));
            args.push(format!(
                "-u {}",
                word(
                    &sub(&format!(
                        "{}:{}",
                        auth.aws_access_key_id, auth.aws_secret_access_key
                    )),
                    seen
                )
            ));
            if !auth.aws_session_token.is_empty() {
                args.push(format!(
                    "-H {}",
                    word(
                        &sub(&format!("x-amz-security-token: {}", auth.aws_session_token)),
                        seen
                    )
                ));
            }
        }
        _ => {}
    }
    let mut has_ct = false;
    for h in headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
    {
        if drops_authorization && h.key.trim().eq_ignore_ascii_case("authorization") {
            continue;
        }
        has_ct |= h.key.trim().eq_ignore_ascii_case("content-type");
        args.push(format!(
            "-H {}",
            word(&format!("{}: {}", h.key.trim(), sub(&h.value)), seen)
        ));
    }
    // Body.
    let ct = match r.body_kind {
        BodyKind::Json | BodyKind::GraphQL => Some("application/json".to_string()),
        BodyKind::Raw if !r.body_content_type.is_empty() => Some(r.body_content_type.clone()),
        _ => None,
    };
    if let Some(ct) = ct.filter(|_| !has_ct) {
        args.push(format!("-H {}", quote(&format!("Content-Type: {ct}"))));
    }
    match r.body_kind {
        BodyKind::None => {}
        BodyKind::Json | BodyKind::Raw => {
            if !r.body.is_empty() {
                args.push(format!("--data-raw {}", word(&sub(&r.body), seen)));
            }
        }
        BodyKind::GraphQL => {
            let vars = serde_json::from_str::<serde_json::Value>(&sub(&r.body_variables))
                .unwrap_or_else(|_| serde_json::json!({}));
            let body = serde_json::json!({ "query": sub(&r.body), "variables": vars });
            args.push(format!("--data-raw {}", word(&body.to_string(), seen)));
        }
        BodyKind::Form => {
            for p in r
                .body_form
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
            {
                args.push(format!(
                    "--data-urlencode {}",
                    word(&format!("{}={}", p.key, sub(&p.value)), seen)
                ));
            }
        }
        BodyKind::Multipart => {
            for m in r
                .body_multipart
                .iter()
                .filter(|m| m.enabled && !m.name.is_empty())
            {
                let v = if m.is_file {
                    format!("{}=@{}", m.name, sub(&m.value))
                } else {
                    format!("{}={}", m.name, sub(&m.value))
                };
                args.push(format!("-F {}", word(&v, seen)));
            }
        }
    }
    let mut out = format!("# {}\n", one_line(title));
    for u in &seen.unsupported[before..] {
        out.push_str(&format!("# unsupported: {u}\n"));
    }
    out.push_str(&args.join(" \\\n  "));
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_quote_literals_and_leave_variables_outside() {
        let mut s = Seen::default();
        assert_eq!(
            word("Authorization: Bearer {{JWT_TOKEN}}", &mut s),
            "'Authorization: Bearer '\"${JWT_TOKEN}\""
        );
        assert_eq!(word("it's", &mut s), "'it'\\''s'");
        assert_eq!(
            url_word("{{BASE}}/executeFlow/{{flow-id}}", &mut s),
            "\"${BASE}/executeFlow/${flow_id}\""
        );
        assert_eq!(url_word("{{BASE}}/a\"b", &mut s), "\"${BASE}\"'/a\"b'");
        assert_eq!(
            word("{{$uuid}}-{{$timestamp}}", &mut s),
            "\"$(uuidgen)\"'-'\"$(date +%s)\""
        );
        assert_eq!(word("{{$isoTimestamp}}", &mut s), "'{{$isoTimestamp}}'");
        assert_eq!(s.unsupported, ["{{$isoTimestamp}}"]);
        assert_eq!(
            s.renamed.get("flow-id").map(String::as_str),
            Some("flow_id")
        );
        assert_eq!(sh_name("1a-b"), "_a_b");
    }
}
