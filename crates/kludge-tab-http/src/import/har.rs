//! HAR 1.2 (`{"log": {"version": ..., "entries": [...]}}`, what a
//! browser's network panel saves): one request per entry, in order -
//! method, URL (the query as params), headers (not HTTP/2 pseudo
//! headers, `Host`, `Content-Length`, `Connection`, `Accept-Encoding`),
//! `postData` (JSON / text by `mimeType`, form `params`, multipart
//! `params` with file parts by `fileName`). Named `METHOD /path` (made
//! unique). The recorded response becomes the request's example
//! (`recorded <status>`; base64 bodies are left out). The collection is
//! named after the first page's title, else `har`.

use std::collections::HashSet;

use serde_json::Value;

use super::{Imported, blank_request, kv, pretty};
use crate::{BodyKind, Collection, Example, MultipartRow};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

const SKIP_HEADERS: &[&str] = &["host", "content-length", "connection", "accept-encoding"];

/// Whether `v` looks like a HAR document.
pub(crate) fn detect(v: &Value) -> bool {
    v.pointer("/log/entries").is_some_and(Value::is_array)
}

/// Parse a HAR 1.2 document.
pub fn parse(text: &str) -> Result<Imported, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("har: {e}"))?;
    if !detect(&v) {
        return Err("har: no `log.entries`".into());
    }
    let name = v
        .pointer("/log/pages/0/title")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("har")
        .trim()
        .to_string();
    let mut imp = Imported {
        collection: Collection {
            name,
            ..Collection::default()
        },
        ..Imported::default()
    };
    let mut used: HashSet<String> = HashSet::new();
    let entries = v
        .pointer("/log/entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for e in &entries {
        let Some(req) = e.get("request") else {
            continue;
        };
        let method = s(req, "method").to_ascii_uppercase();
        let url = s(req, "url");
        if url.is_empty() {
            continue;
        }
        let (base, query) = super::split_query(url);
        let path = base
            .split_once("://")
            .map(|(_, r)| r.find('/').map_or("/", |i| &r[i..]))
            .unwrap_or(&base)
            .to_string();
        let mut nm = format!("{method} {path}");
        let stem = nm.clone();
        let mut n = 2;
        while !used.insert(nm.to_lowercase()) {
            nm = format!("{stem} ({n})");
            n += 1;
        }
        let mut r = blank_request(&nm, if method.is_empty() { "GET" } else { &method });
        r.url = base;
        r.params = match req.get("queryString").and_then(Value::as_array) {
            Some(qs) if !qs.is_empty() => qs
                .iter()
                .map(|p| kv(s(p, "name"), s(p, "value"), true))
                .collect(),
            _ => query.iter().map(|(k, val)| kv(k, val, true)).collect(),
        };
        r.headers = req
            .get("headers")
            .and_then(Value::as_array)
            .map(|hs| {
                hs.iter()
                    .filter(|h| {
                        let n = s(h, "name");
                        !n.is_empty()
                            && !n.starts_with(':')
                            && !SKIP_HEADERS.contains(&n.to_ascii_lowercase().as_str())
                    })
                    .map(|h| kv(s(h, "name"), s(h, "value"), true))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(pd) = req.get("postData") {
            let mime = s(pd, "mimeType");
            let base_mime = mime
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let params: Vec<&Value> = pd
                .get("params")
                .and_then(Value::as_array)
                .map(|a| a.iter().collect())
                .unwrap_or_default();
            match base_mime.as_str() {
                "application/x-www-form-urlencoded" if !params.is_empty() => {
                    r.body_kind = BodyKind::Form;
                    r.body_form = params
                        .iter()
                        .map(|p| kv(s(p, "name"), s(p, "value"), true))
                        .collect();
                }
                "multipart/form-data" if !params.is_empty() => {
                    r.body_kind = BodyKind::Multipart;
                    r.body_multipart = params
                        .iter()
                        .map(|p| {
                            let file = !s(p, "fileName").is_empty();
                            MultipartRow {
                                enabled: true,
                                name: s(p, "name").to_string(),
                                value: if file {
                                    s(p, "fileName").to_string()
                                } else {
                                    s(p, "value").to_string()
                                },
                                is_file: file,
                                content_type: s(p, "contentType").to_string(),
                            }
                        })
                        .collect();
                    // The boundary is reqwest's now.
                    r.headers
                        .retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
                }
                m if m.contains("json") => {
                    r.body_kind = BodyKind::Json;
                    r.body = pretty(s(pd, "text"));
                    r.headers
                        .retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
                }
                _ if !s(pd, "text").is_empty() => {
                    r.body_kind = BodyKind::Raw;
                    r.body_content_type = mime.to_string();
                    r.body = s(pd, "text").to_string();
                    r.headers
                        .retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
                }
                _ => {}
            }
        }
        if let Some(resp) = e.get("response") {
            let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
            let content = resp.get("content");
            let base64 = content.is_some_and(|c| s(c, "encoding") == "base64");
            if status > 0 && !base64 {
                r.examples.push(Example {
                    name: format!("recorded {status}"),
                    status,
                    headers: resp
                        .get("headers")
                        .and_then(Value::as_array)
                        .map(|hs| {
                            hs.iter()
                                .map(|h| (s(h, "name").to_string(), s(h, "value").to_string()))
                                .collect()
                        })
                        .unwrap_or_default(),
                    body: content
                        .map(|c| s(c, "text").to_string())
                        .unwrap_or_default(),
                    saved_at: 0,
                });
            }
        }
        imp.collection.requests.push(r);
    }
    if imp.collection.requests.is_empty() {
        imp.notes.push("har: no entry with a request URL".into());
    }
    Ok(imp)
}
