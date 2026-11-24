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
//!    captures the middle (never empty); a saved URL starting with a
//!    `{{VAR}}` (`{{BASE}}/x`) absorbs the curl's origin and any leading
//!    segments, uncaptured - **whether or not the profile resolves it**
//!    (8.5: the host is the environment's, so a curl from local and one
//!    from dev land on the same request); a URL whose origin is typed out
//!    must equal the curl's (scheme, host, port; any case) and the
//!    segment counts too;
//! 4. query: every enabled param whose value is one `{{VAR}}` captures the
//!    curl's value of that name (missing: no match); a literal one must
//!    be equal.
//!
//! The best is the one with the most literal segments; among those tied,
//! the one whose resolved origin is the curl's ([`best`]); else a tie.
//! No match: [`nearest`] names the request that came closest and why.

use std::collections::BTreeMap;

use serde::Serialize;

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
    /// Its URL resolved over the vars has the curl's origin (the tie-break).
    pub home: bool,
}

/// The request a curl that matched nothing came closest to (8.5; `near`
/// in the dry run's JSON): its path and why it is not a match. The
/// reason names path segments and hosts, never a query or captured value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Near {
    /// `collection/folder/name`.
    pub path: String,
    /// `segment 3: excecuteFlow is not executeFlow` - the saved
    /// request's side first.
    pub why: String,
}

/// Why one request is not the curl: how many path segments still agreed
/// (compared from the right), and whether it is close - one agrees and
/// every one that differs is a near spelling ([`similar`]).
struct Miss {
    agree: usize,
    close: bool,
    why: String,
}

/// Every request of `c` with `curl`'s method: its index, path and the
/// match or the miss, in the collection's order.
fn tried(
    c: &Collection,
    profile: &BTreeMap<String, String>,
    curl: &SavedRequest,
) -> Vec<(usize, String, Result<Match, Miss>)> {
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
        let (raw, params) = crate::resolve_path_params(r.url.trim(), &r.params);
        // A leading `{{VAR}}` stays as it is (it absorbs the origin); the
        // rest resolves.
        let (head, rest) = leading_var(&raw);
        let (url, mut query) =
            super::split_query(&format!("{head}{}", crate::apply_vars(rest, &vars)));
        query.extend(
            params
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
                .map(|p| (p.key.clone(), crate::apply_vars(&p.value, &vars))),
        );
        let resolved = Url::parse(&super::split_query(&crate::apply_vars(&raw, &vars)).0)
            .and_then(|u| u.origin);
        let home = resolved.is_some() && resolved == curl_at.origin;
        let Some(req) = Url::parse(&url) else {
            continue;
        };
        let path = format!("{}/{}", c.name, crate::headless::request_rel(r));
        let got = match_one(&req, &query, &curl_at, &curl_query).map(|mut m| {
            m.req = i;
            m.path = path.clone();
            m.home = home;
            m
        });
        out.push((i, path, got));
    }
    out
}

/// Every request of `c` that `curl` (the command's request) matches,
/// in the collection's order. `profile` is the profile's `{{KEY}}` map.
pub(crate) fn matches(
    c: &Collection,
    profile: &BTreeMap<String, String>,
    curl: &SavedRequest,
) -> Vec<Match> {
    tried(c, profile, curl)
        .into_iter()
        .filter_map(|(_, _, got)| got.ok())
        .collect()
}

/// When `curl` matches no request of `c`: the close one (a segment
/// agrees, every differing one is a near spelling) with its method whose
/// path agrees in the most segments compared from the right (the first
/// on a tie), and why it is not a match - `None` when one matches or
/// none is close.
pub(crate) fn nearest(
    c: &Collection,
    profile: &BTreeMap<String, String>,
    curl: &SavedRequest,
) -> Option<Near> {
    let all = tried(c, profile, curl);
    if all.iter().any(|(_, _, got)| got.is_ok()) {
        return None;
    }
    let mut best: Option<(usize, Near)> = None;
    for (_, path, got) in all {
        let Err(miss) = got else { continue };
        if !miss.close {
            continue;
        }
        if best.as_ref().is_none_or(|(a, _)| miss.agree > *a) {
            best = Some((
                miss.agree,
                Near {
                    path,
                    why: miss.why,
                },
            ));
        }
    }
    best.map(|(_, n)| n)
}

/// The best of `found`: the most literal segments, then the one whose
/// resolved origin is the curl's. `Err((a, b))`: the first two still tied.
pub(crate) fn best(found: &[Match]) -> Result<Option<&Match>, (String, String)> {
    let Some(top) = found.iter().map(|m| m.literals).max() else {
        return Ok(None);
    };
    let tied: Vec<&Match> = found.iter().filter(|m| m.literals == top).collect();
    if let [one] = tied.as_slice() {
        return Ok(Some(one));
    }
    let home: Vec<&Match> = tied.iter().copied().filter(|m| m.home).collect();
    match (home.as_slice(), tied.as_slice()) {
        ([one], _) => Ok(Some(one)),
        ([a, b, ..], _) | (_, [a, b, ..]) => Err((a.path.clone(), b.path.clone())),
        _ => Ok(None),
    }
}

/// `({{VAR}}, rest)` for a URL starting with a `{{VAR}}`, else `("", url)`.
fn leading_var(url: &str) -> (&str, &str) {
    let t = url.trim_start();
    match t.strip_prefix("{{").and_then(|r| r.find("}}")) {
        Some(j) => t.split_at(j + 4),
        None => ("", url),
    }
}

/// A URL cut for the match: its origin (scheme, host, port) or a leading
/// `{{VAR}}` that absorbs one, and its path segments.
#[derive(Debug)]
struct Url {
    /// `None` = the URL starts with a `{{VAR}}`.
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
            _ => (authority, default_port(&scheme)),
        };
        Some(Url {
            origin: Some((scheme, host.to_ascii_lowercase(), port)),
            segs: segments(path),
        })
    }
}

fn default_port(scheme: &str) -> u16 {
    match scheme {
        "https" | "wss" => 443,
        _ => 80,
    }
}

fn segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `host` or `host:port` when the port is not its scheme's default.
fn host_text((scheme, host, port): &(String, String, u16)) -> String {
    if *port == default_port(scheme) {
        host.clone()
    } else {
        format!("{host}:{port}")
    }
}

/// Why origin `ours` (the saved request's) is not the curl's `theirs`.
fn origin_why(ours: &(String, String, u16), theirs: Option<&(String, String, u16)>) -> String {
    match theirs {
        Some(t) if t.0 != ours.0 && t.1 == ours.1 => format!(
            "origin {}://{} is not {}://{}",
            ours.0,
            host_text(ours),
            t.0,
            host_text(t)
        ),
        Some(t) => format!("host {} is not {}", host_text(ours), host_text(t)),
        None => format!("host {} is not the curl's", host_text(ours)),
    }
}

/// A literal segment one or two edits from the curl's (any case): a
/// typo, not another endpoint.
fn similar(ours: &str, theirs: &str) -> bool {
    if ours.contains("{{") {
        return false;
    }
    let a: Vec<char> = ours.to_lowercase().chars().collect();
    let b: Vec<char> = theirs.to_lowercase().chars().collect();
    if a.len().abs_diff(b.len()) > 2 {
        return false;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()] <= 2
}

/// One saved segment against the curl's: `Ok((literal, captures))`, or
/// why not.
fn segment(seg: &str, got: &str) -> Result<(bool, Vec<(String, String)>), String> {
    let pieces = pieces(seg);
    if pieces.iter().all(|p| matches!(p, Piece::Lit(_))) {
        return if seg == got {
            Ok((true, Vec::new()))
        } else {
            Err(format!("{seg} is not {got}"))
        };
    }
    let mut found = Vec::new();
    if glob(&pieces, got, &mut found) {
        Ok((false, found))
    } else {
        Err(format!("{seg} does not match {got}"))
    }
}

/// A request URL (its leading `{{VAR}}` kept, the rest resolved; its
/// query) against the curl's.
fn match_one(
    req: &Url,
    query: &[(String, String)],
    curl: &Url,
    curl_query: &[(String, String)],
) -> Result<Match, Miss> {
    let (n, m) = (req.segs.len(), curl.segs.len());
    // Right-aligned: every position both have, its captures kept by
    // position; the first that differs from the right is the reason.
    let mut per: Vec<Vec<(String, String)>> = Vec::new();
    let (mut agree, mut literals) = (0, 0);
    let mut all_similar = true;
    let mut seg_why = None;
    for j in 0..n.min(m) {
        match segment(&req.segs[n - 1 - j], &curl.segs[m - 1 - j]) {
            Ok((lit, caps)) => {
                agree += 1;
                literals += usize::from(lit);
                per.push(caps);
            }
            Err(why) => {
                all_similar &= similar(&req.segs[n - 1 - j], &curl.segs[m - 1 - j]);
                seg_why.get_or_insert_with(|| format!("segment {}: {why}", n - j));
            }
        }
    }
    let close = agree > 0 && all_similar;
    let miss = |why: String| Miss { agree, close, why };
    let count_why = || format!("{n} segments, the curl has {m}");
    match &req.origin {
        Some(o) if curl.origin.as_ref() != Some(o) => {
            return Err(miss(origin_why(o, curl.origin.as_ref())));
        }
        Some(_) if n != m => return Err(miss(count_why())),
        None if n > m => return Err(miss(count_why())),
        _ => {}
    }
    if let Some(why) = seg_why {
        return Err(miss(why));
    }
    let mut caps: Vec<(String, String)> = Vec::new();
    for (k, v) in per.into_iter().rev().flatten() {
        add_capture(&mut caps, k, v).map_err(miss)?;
    }
    for (k, v) in query.iter().filter(|(k, _)| !k.is_empty()) {
        let theirs = curl_query.iter().find(|(ck, _)| ck == k).map(|(_, v)| v);
        let Some(theirs) = theirs else {
            return Err(miss(format!("query {k}: the curl has none")));
        };
        match whole_var(v) {
            Some(var) => add_capture(&mut caps, var, theirs.clone()).map_err(miss)?,
            None if theirs != v => {
                return Err(miss(format!("query {k}: the curl's value differs")));
            }
            None => {}
        }
    }
    Ok(Match {
        req: 0,
        path: String::new(),
        captures: caps,
        literals,
        home: false,
    })
}

/// `var = value` into `caps`; the same var twice with another value: no
/// match (the reason names the var, never a value).
fn add_capture(caps: &mut Vec<(String, String)>, var: String, value: String) -> Result<(), String> {
    match caps.iter().find(|(k, _)| *k == var) {
        Some((_, v)) if *v != value => Err(format!("{{{{{var}}}}} takes two values")),
        Some(_) => Ok(()),
        None => {
            caps.push((var, value));
            Ok(())
        }
    }
}

/// The flow endpoints (8.9, `docs/plans/kludge-flows-section.md`): a URL
/// whose path ends `<word>/<id>` for one of these words (any case) is a
/// flow target - a curl of one is always a flow, never a request.
pub const FLOW_TARGETS: [&str; 2] = ["executeFlow", "previewWorkflow"];

/// The flow word (as [`FLOW_TARGETS`] spells it) and the id of `url` when
/// its path ends `<word>/<id>` (query and fragment ignored, a trailing `/`
/// too): `{{CFAAS_HOST}}/api/v1/executeFlow/{{FLOWID}}` is
/// `("executeFlow", "{{FLOWID}}")`.
pub fn flow_target(url: &str) -> Option<(&'static str, String)> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let mut segs = path.rsplit('/').filter(|s| !s.trim().is_empty());
    let id = segs.next()?.trim();
    let word = segs.next()?.trim();
    let word = FLOW_TARGETS.iter().find(|w| w.eq_ignore_ascii_case(word))?;
    Some((word, id.to_string()))
}

/// A flow target whose id is one `{{VAR}}` (the request a flow fills,
/// `executeFlow/{{FLOWID}}`): the word and `VAR`.
pub fn flow_template_var(url: &str) -> Option<(&'static str, String)> {
    let (word, id) = flow_target(url)?;
    whole_var(&id).map(|v| (word, v))
}

/// A flow target whose id is literal text, no `{{` (a curl's, or a
/// request saved with the id typed in): the word and the id.
pub fn flow_literal(url: &str) -> Option<(&'static str, String)> {
    flow_target(url).filter(|(_, id)| !id.contains("{{") && !id.contains("}}"))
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
        // 8.5: BASE resolved still absorbs the origin and leading
        // segments - another host, another prefix.
        let base = [("BASE", "https://h.test/api/v1")];
        assert_eq!(found(&c, &base, cmd).len(), 1);
        assert_eq!(
            found(&c, &base, "curl -X POST https://other.test/api/v1/executeFlow/1"),
            [("flows/executeFlow".to_string(), caps(&[("FLOW_ID", "1")]))]
        );
        assert_eq!(found(&c, &base, "curl -X POST https://h.test/v1/executeFlow/1").len(), 1);
        // An origin typed out in full stays strict: the host, then the
        // segment count.
        let typed = col(&[(
            "executeFlow",
            "POST",
            "https://h.test/api/v1/executeFlow/{{FLOW_ID}}",
        )]);
        assert_eq!(found(&typed, &[], cmd).len(), 1);
        assert_eq!(
            found(&typed, &[], "curl -X POST HTTPS://H.TEST:443/api/v1/executeFlow/1").len(),
            1
        );
        assert!(found(&typed, &[], "curl -X POST https://other.test/api/v1/executeFlow/1").is_empty());
        assert!(found(&typed, &[], "curl -X POST https://h.test/v1/executeFlow/1").is_empty());
        // So does one whose host is a var inside a typed-out origin.
        let host_var = col(&[("x", "POST", "https://{{HOST}}/api/v1/executeFlow/{{FLOW_ID}}")]);
        assert_eq!(found(&host_var, &[("HOST", "h.test")], cmd).len(), 1);
        assert!(found(&host_var, &[("HOST", "other.test")], cmd).is_empty());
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

    fn near(c: &Collection, profile: &[(&str, &str)], cmd: &str) -> Option<(String, String)> {
        let p: BTreeMap<String, String> = profile
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        nearest(c, &p, &curl(cmd)).map(|n| (n.path, n.why))
    }

    /// The user's two curls (2026-11-17, fake ids and tokens): one from
    /// localhost:8002, one from the dev host, against requests whose
    /// `{{CFAAS_HOST}}` the profile resolves to a third host (and with the
    /// `//` the collection has) - both are entries capturing FLOW_ID.
    #[test]
    fn curls_from_two_environments_match_a_resolved_host_var() {
        let c = col(&[
            (
                "executeFlow",
                "POST",
                "{{CFAAS_HOST}}//api/v1/executeFlow/{{FLOW_ID}}",
            ),
            (
                "previewWorkflow",
                "POST",
                "{{CFAAS_HOST}}//api/v1/previewWorkflow/{{FLOW_ID}}",
            ),
        ]);
        let profile = [("CFAAS_HOST", "https://cfaas-qa.example.test")];
        let local = "curl -X POST http://localhost:8002/api/v1/executeFlow/6a96aaaa_6908bbbb \
            -H 'Authorization: Bearer tok-local' -H 'Content-Type: application/json' \
            -d '{\"input\":{\"a\":1}}'";
        let dev = "curl -X POST https://cfaas-dev.example.test/api/v1/previewWorkflow/6af2cccc_6a21dddd \
            -H 'Authorization: Bearer tok-dev' -H 'Content-Type: application/json' \
            -H 'appid: 123' -H 'fsreqid: r-1' -H 'workplaceAccountId: w-9' \
            -d '{\"input\":{}}'";
        assert_eq!(
            found(&c, &profile, local),
            [(
                "flows/executeFlow".to_string(),
                caps(&[("FLOW_ID", "6a96aaaa_6908bbbb")])
            )]
        );
        assert_eq!(
            found(&c, &profile, dev),
            [(
                "flows/previewWorkflow".to_string(),
                caps(&[("FLOW_ID", "6af2cccc_6a21dddd")])
            )]
        );
        // Unresolved, the same.
        assert_eq!(found(&c, &[], local).len(), 1);
        assert_eq!(near(&c, &profile, local), None);
    }

    /// Two requests matching with as many literals: the one whose resolved
    /// origin is the curl's wins; when that does not settle it, a tie.
    #[test]
    fn the_curls_own_origin_breaks_a_tie() {
        let mut c = col(&[
            ("dev", "GET", "{{DEV}}/items/{{ID}}"),
            ("local", "GET", "{{LOCAL}}/items/{{ID}}"),
        ]);
        let p: BTreeMap<String, String> = [
            ("DEV", "https://dev.test"),
            ("LOCAL", "http://localhost:8002"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let all = matches(&c, &p, &curl("curl http://localhost:8002/items/7"));
        assert_eq!(all.len(), 2);
        let m = best(&all).unwrap().unwrap();
        assert_eq!((m.path.as_str(), m.captures.clone()), ("flows/local", caps(&[("ID", "7")])));
        let all = matches(&c, &p, &curl("curl https://dev.test/items/7"));
        assert_eq!(best(&all).unwrap().unwrap().path, "flows/dev");
        // A third host: neither is home - a tie.
        let all = matches(&c, &p, &curl("curl https://qa.test/items/7"));
        assert_eq!(
            best(&all).unwrap_err(),
            ("flows/dev".to_string(), "flows/local".to_string())
        );
        // Both home: still a tie.
        c.requests[1].url = "{{DEV}}/items/{{ID}}".into();
        let all = matches(&c, &p, &curl("curl https://dev.test/items/7"));
        assert!(best(&all).is_err());
    }

    /// No match: the request that came closest and why - a one-letter
    /// segment, a typed-out host, a segment count; null with a match or
    /// nothing close; never a query value.
    #[test]
    fn near_names_the_closest_request_and_why() {
        let c = col(&[
            ("users", "POST", "{{BASE}}/users/{{ID}}"),
            ("run", "POST", "{{BASE}}/api/v1/runFlwo/{{FLOW_ID}}"),
        ]);
        let cmd = "curl -X POST https://h.test/api/v1/runFlow/42";
        assert!(found(&c, &[], cmd).is_empty());
        assert_eq!(
            near(&c, &[], cmd),
            Some(("flows/run".into(), "segment 3: runFlwo is not runFlow".into()))
        );
        // A two-segment request with a typo is near; another endpoint is not.
        let short = col(&[("exec", "POST", "{{BASE}}/executeFlow/{{FLOW_ID}}")]);
        assert_eq!(
            near(&short, &[], "curl -X POST https://h.test/executeFlo/1"),
            Some(("flows/exec".into(), "segment 1: executeFlow is not executeFlo".into()))
        );
        assert_eq!(near(&short, &[], "curl -X POST https://h.test/previewFlow/1"), None);
        // A host typed out.
        let typed = col(&[("run", "POST", "https://dev.test/api/v1/runFlow/{{FLOW_ID}}")]);
        assert_eq!(
            near(&typed, &[], "curl -X POST http://localhost:8002/api/v1/runFlow/42"),
            Some(("flows/run".into(), "host dev.test is not localhost:8002".into()))
        );
        assert_eq!(
            near(&typed, &[], "curl -X POST http://dev.test/api/v1/runFlow/42"),
            Some(("flows/run".into(), "origin https://dev.test is not http://dev.test".into()))
        );
        assert_eq!(
            near(&typed, &[], "curl -X POST https://dev.test/x/y/api/v1/runFlow/42"),
            Some(("flows/run".into(), "4 segments, the curl has 6".into()))
        );
        // More segments saved than the curl has, under a `{{BASE}}`.
        let long = col(&[("run", "POST", "{{BASE}}/a/api/v1/runFlow/{{FLOW_ID}}")]);
        assert_eq!(
            near(&long, &[], "curl -X POST https://h.test/v1/runFlow/42"),
            Some(("flows/run".into(), "5 segments, the curl has 3".into()))
        );
        // A query param the curl lacks or sends otherwise: named, no value.
        let mut q = col(&[("run", "POST", "{{BASE}}/runFlow/{{FLOW_ID}}")]);
        q.requests[0].params = vec![crate::import::kv("token", "s3cret", true)];
        let why = near(&q, &[], "curl -X POST 'https://h.test/runFlow/1?token=other'");
        assert_eq!(why, Some(("flows/run".into(), "query token: the curl's value differs".into())));
        // A match, nothing close, another method: null.
        assert_eq!(near(&c, &[], "curl -X POST https://h.test/api/v1/runFlwo/42"), None);
        assert_eq!(near(&c, &[], "curl -X POST https://h.test/a/b/c/d"), None);
        assert_eq!(near(&c, &[], "curl https://h.test/api/v1/runFlow/42"), None);
    }
}
