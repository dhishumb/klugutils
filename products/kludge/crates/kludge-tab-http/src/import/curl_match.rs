//! Which request of a collection a curl command is (8.1; the contract's
//! section B, `kludge http import --curl`): a match turns the command
//! into an entry of that request instead of a new request.
//!
//! For each request of the collection ([`matches`]):
//!
//! 1. the same method (any case);
//! 2. its URL (`:id` path params filled) resolved over the collection's
//!    and the profile's vars - what is left as `{{VAR}}` captures;
//! 3. path segments compared **from the right**: a literal segment equals
//!    (case-sensitive); a segment holding `{{VAR}}` with literal text
//!    around it (`previewFlow{{FLOW_ID}}`) matches by that text and
//!    captures the middle (never empty); a URL still starting with a
//!    `{{VAR}}` (an unresolved `{{BASE}}`) absorbs the curl's origin and
//!    any leading segments, uncaptured; a resolved origin must equal the
//!    curl's (scheme, host, port; any case) and the segment counts too;
//! 4. query: every enabled param whose value is one `{{VAR}}` captures the
//!    curl's value of that name (missing: no match); a literal one must
//!    be equal.
//!
//! The best is the one with the most literal segments; [`best`] says
//! when two are tied.

use std::collections::BTreeMap;

use crate::{Collection, SavedRequest};

/// One request a command matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Match {
    /// Its index in the collection's `requests`.
    pub req: usize,
    /// `collection/folder/name`, as `kludge http ls` prints it.
    pub path: String,
    /// `VAR` -> value, in URL order (path left to right, then query).
    pub captures: Vec<(String, String)>,
    /// How many path segments matched as literals.
    pub literals: usize,
}

/// Every request of `c` that `curl` (the command's request) matches,
/// in the collection's order. `profile` is the profile's `{{KEY}}` map.
pub(crate) fn matches(
    c: &Collection,
    profile: &BTreeMap<String, String>,
    curl: &SavedRequest,
) -> Vec<Match> {
    let (curl_url, mut curl_query) = super::split_query(curl.url.trim());
    curl_query.extend(
        curl.params
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| (p.key.clone(), p.value.clone())),
    );
    let Some(curl_at) = Url::parse(&curl_url) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in crate::runner::requests_in_order(c, "") {
        let r = &c.requests[i];
        if r.method.eq_ignore_ascii_case("WS") || !r.method.eq_ignore_ascii_case(&curl.method) {
            continue;
        }
        let mut vars: BTreeMap<String, String> =
            crate::inherit::vars_for(c, &r.folder).into_iter().collect();
        vars.extend(profile.iter().map(|(k, v)| (k.clone(), v.clone())));
        let (url, params) = crate::resolve_path_params(r.url.trim(), &r.params);
        let (url, mut query) = super::split_query(&crate::apply_vars(&url, &vars));
        query.extend(
            params
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
                .map(|p| (p.key.clone(), crate::apply_vars(&p.value, &vars))),
        );
        let Some(mut m) = match_one(&url, &query, &curl_at, &curl_query) else {
            continue;
        };
        m.req = i;
        m.path = format!("{}/{}", c.name, crate::headless::request_rel(r));
        out.push(m);
    }
    out
}

/// The best of `found`: the most literal segments. `Err((a, b))`: the
/// first two tied at the top.
pub(crate) fn best(found: &[Match]) -> Result<Option<&Match>, (String, String)> {
    let Some(top) = found.iter().map(|m| m.literals).max() else {
        return Ok(None);
    };
    let tied: Vec<&Match> = found.iter().filter(|m| m.literals == top).collect();
    match tied.as_slice() {
        [one] => Ok(Some(one)),
        [a, b, ..] => Err((a.path.clone(), b.path.clone())),
        [] => Ok(None),
    }
}

/// A URL cut for the match: its origin (scheme, host, port) or a leading
/// `{{VAR}}` that absorbs one, and its path segments.
#[derive(Debug)]
struct Url {
    /// `None` = the URL starts with an unresolved `{{VAR}}`.
    origin: Option<(String, String, u16)>,
    segs: Vec<String>,
}

impl Url {
    fn parse(url: &str) -> Option<Url> {
        let url = url.split('#').next().unwrap_or("").trim();
        if url.starts_with("{{") {
            let end = url.find("}}")? + 2;
            let rest = &url[end..];
            // `{{BASE}}api/x`: the text up to the first `/` goes with it.
            let rest = match rest.find('/') {
                Some(i) => &rest[i..],
                None => "",
            };
            return Some(Url {
                origin: None,
                segs: segments(rest),
            });
        }
        let (scheme, rest) = match url.split_once("://") {
            Some((s, r)) => (s.to_ascii_lowercase(), r),
            None => ("http".to_string(), url),
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
                (h, p.parse().ok()?)
            }
            _ => (
                authority,
                match scheme.as_str() {
                    "https" | "wss" => 443,
                    _ => 80,
                },
            ),
        };
        Some(Url {
            origin: Some((scheme, host.to_ascii_lowercase(), port)),
            segs: segments(path),
        })
    }
}

fn segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// A resolved request URL (and its query) against the curl's.
fn match_one(
    url: &str,
    query: &[(String, String)],
    curl: &Url,
    curl_query: &[(String, String)],
) -> Option<Match> {
    let req = Url::parse(url)?;
    match &req.origin {
        Some(o) if curl.origin.as_ref() != Some(o) => return None,
        Some(_) if req.segs.len() != curl.segs.len() => return None,
        None if req.segs.len() > curl.segs.len() => return None,
        _ => {}
    }
    let mut caps: Vec<(String, String)> = Vec::new();
    let mut literals = 0;
    let off = curl.segs.len() - req.segs.len();
    for (i, seg) in req.segs.iter().enumerate() {
        let got = &curl.segs[off + i];
        let pieces = pieces(seg);
        if pieces.iter().all(|p| matches!(p, Piece::Lit(_))) {
            if seg != got {
                return None;
            }
            literals += 1;
            continue;
        }
        let mut found = Vec::new();
        if !glob(&pieces, got, &mut found) {
            return None;
        }
        for (k, v) in found {
            add_capture(&mut caps, k, v)?;
        }
    }
    for (k, v) in query.iter().filter(|(k, _)| !k.is_empty()) {
        let theirs = curl_query.iter().find(|(ck, _)| ck == k).map(|(_, v)| v);
        match whole_var(v) {
            Some(var) => add_capture(&mut caps, var, theirs?.clone())?,
            None => {
                if theirs? != v {
                    return None;
                }
            }
        }
    }
    Some(Match {
        req: 0,
        path: String::new(),
        captures: caps,
        literals,
    })
}

/// `var = value` into `caps`; the same var twice with another value: no
/// match.
fn add_capture(caps: &mut Vec<(String, String)>, var: String, value: String) -> Option<()> {
    match caps.iter().find(|(k, _)| *k == var) {
        Some((_, v)) if *v != value => None,
        Some(_) => Some(()),
        None => {
            caps.push((var, value));
            Some(())
        }
    }
}

/// `{{VAR}}` alone (trimmed): `VAR`.
fn whole_var(v: &str) -> Option<String> {
    let t = v.trim();
    let inner = t.strip_prefix("{{")?.strip_suffix("}}")?;
    (!inner.contains("{{") && !inner.contains("}}") && !inner.trim().is_empty())
        .then(|| inner.trim().to_string())
}

#[derive(Debug)]
enum Piece {
    Lit(String),
    Var(String),
}

/// A segment cut into literal text and `{{VAR}}`s.
fn pieces(seg: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut rest = seg;
    while let Some(i) = rest.find("{{") {
        let Some(j) = rest[i + 2..].find("}}") else {
            break;
        };
        if i > 0 {
            out.push(Piece::Lit(rest[..i].to_string()));
        }
        out.push(Piece::Var(rest[i + 2..i + 2 + j].trim().to_string()));
        rest = &rest[i + 2 + j + 2..];
    }
    if !rest.is_empty() {
        out.push(Piece::Lit(rest.to_string()));
    }
    out
}

/// Whether `text` is `pieces` (each var taking one or more characters,
/// the shortest first); the vars' values into `caps`.
fn glob(pieces: &[Piece], text: &str, caps: &mut Vec<(String, String)>) -> bool {
    match pieces.split_first() {
        None => text.is_empty(),
        Some((Piece::Lit(l), rest)) => {
            text.starts_with(l.as_str()) && glob(rest, &text[l.len()..], caps)
        }
        Some((Piece::Var(v), rest)) => {
            let ends: Vec<usize> = text.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
            for end in ends {
                let mut inner = Vec::new();
                if glob(rest, &text[end..], &mut inner) {
                    caps.push((v.clone(), text[..end].to_string()));
                    caps.extend(inner);
                    return true;
                }
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(reqs: &[(&str, &str, &str)]) -> Collection {
        let mut c = Collection {
            name: "flows".into(),
            ..Collection::default()
        };
        for (name, method, url) in reqs {
            let mut r = crate::import::blank_request(name, method);
            r.url = url.to_string();
            c.requests.push(r);
        }
        c
    }

    fn curl(cmd: &str) -> SavedRequest {
        super::super::curl_request(cmd).unwrap()
    }

    fn found(
        c: &Collection,
        profile: &[(&str, &str)],
        cmd: &str,
    ) -> Vec<(String, Vec<(String, String)>)> {
        let p: BTreeMap<String, String> = profile
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        matches(c, &p, &curl(cmd))
            .into_iter()
            .map(|m| (m.path, m.captures))
            .collect()
    }

    fn caps(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// `{{BASE}}` unresolved absorbs the origin and leading segments;
    /// resolved, the origin and the segment count must agree; a segment
    /// with text around its var (`previewFlow{{FLOW_ID}}`) captures the
    /// middle.
    #[test]
    fn right_aligned_segments_with_base_resolved_and_unresolved() {
        let c = col(&[
            ("executeFlow", "POST", "{{BASE}}/executeFlow/{{FLOW_ID}}"),
            ("previewFlow", "POST", "{{BASE}}/previewFlow{{FLOW_ID}}"),
        ]);
        let cmd = "curl -X POST https://h.test/api/v1/executeFlow/1234";
        assert_eq!(
            found(&c, &[], cmd),
            [(
                "flows/executeFlow".to_string(),
                caps(&[("FLOW_ID", "1234")])
            )]
        );
        assert_eq!(
            found(&c, &[], "curl -X POST https://h.test/previewFlow77"),
            [("flows/previewFlow".to_string(), caps(&[("FLOW_ID", "77")]))]
        );
        // BASE resolved: the origin must match and nothing is absorbed.
        let base = [("BASE", "https://h.test/api/v1")];
        assert_eq!(found(&c, &base, cmd).len(), 1);
        assert!(
            found(
                &c,
                &base,
                "curl -X POST https://other.test/api/v1/executeFlow/1"
            )
            .is_empty()
        );
        assert!(found(&c, &base, "curl -X POST https://h.test/v1/executeFlow/1").is_empty());
        assert!(
            found(
                &c,
                &base,
                "curl -X POST HTTPS://H.TEST:443/api/v1/executeFlow/1"
            )
            .len()
                == 1
        );
        // A literal segment is case-sensitive; the method any case.
        assert!(found(&c, &[], "curl -X POST https://h.test/executeflow/1").is_empty());
        assert!(found(&c, &[], "curl -X post https://h.test/executeFlow/1").len() == 1);
        // `previewFlow` with nothing after it captures nothing: no match.
        assert!(found(&c, &[], "curl -X POST https://h.test/previewFlow").is_empty());
    }

    /// A `{{VAR}}` query param captures the curl's value of that name
    /// (missing: no match); a literal one must be equal; another method
    /// is no match.
    #[test]
    fn query_captures_literals_and_the_method() {
        let mut c = col(&[("run", "GET", "{{BASE}}/run")]);
        c.requests[0].params = vec![
            crate::import::kv("flow", "{{FLOW_ID}}", true),
            crate::import::kv("mode", "fast", true),
        ];
        assert_eq!(
            found(&c, &[], "curl 'https://h.test/run?mode=fast&flow=9&x=1'"),
            [("flows/run".to_string(), caps(&[("FLOW_ID", "9")]))]
        );
        assert!(found(&c, &[], "curl 'https://h.test/run?mode=slow&flow=9'").is_empty());
        assert!(found(&c, &[], "curl 'https://h.test/run?mode=fast'").is_empty());
        assert!(
            found(
                &c,
                &[],
                "curl -X POST 'https://h.test/run?mode=fast&flow=9'"
            )
            .is_empty()
        );
    }

    /// Two requests matching with as many literal segments tie; one with
    /// more literals wins.
    #[test]
    fn the_tie_rule() {
        let c = col(&[
            ("a", "GET", "{{BASE}}/items/{{ID}}"),
            ("b", "GET", "{{BASE}}/items/{{SKU}}"),
            ("c", "GET", "{{BASE}}/{{KIND}}/{{ID}}"),
        ]);
        let all = matches(&c, &BTreeMap::new(), &curl("curl https://h.test/items/7"));
        assert_eq!(all.len(), 3);
        assert_eq!(
            best(&all).unwrap_err(),
            ("flows/a".to_string(), "flows/b".to_string())
        );
        let c = col(&[
            ("a", "GET", "{{BASE}}/items/{{ID}}"),
            ("c", "GET", "{{BASE}}/{{KIND}}/{{ID}}"),
        ]);
        let all = matches(&c, &BTreeMap::new(), &curl("curl https://h.test/items/7"));
        assert_eq!(best(&all).unwrap().unwrap().path, "flows/a");
    }
}
