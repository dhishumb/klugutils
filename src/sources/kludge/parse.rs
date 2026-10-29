//! Kludge's CLI output (5.16.2, measured 2026-10-29) turned into menu
//! levels. Every parser is pure; the fixtures under `../testdata/` are
//! real output from this machine.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::{Built, Item, RunVerb, TokenInfo};

/// `kludge http ls --json`: `[{method, path, url}]`, `path` =
/// `collection/folder/…/name`. Collections, then folders, then requests,
/// all in the order the listing gives them (Kludge's tree order).
pub fn http_tree(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Req {
        method: String,
        path: String,
        #[serde(default)]
        url: String,
    }
    let reqs: Vec<Req> = serde_json::from_str(json).map_err(|e| format!("http ls: {e}"))?;
    let mut top: Vec<Built> = Vec::new();
    for r in reqs {
        let parts: Vec<&str> = r.path.split('/').collect();
        let (name, groups) = parts.split_last().ok_or("http ls: an empty path")?;
        let mut level = &mut top;
        for g in groups {
            let i = match level
                .iter()
                .position(|b| b.item == Item::Folder && b.text == *g)
            {
                Some(i) => i,
                None => {
                    level.push(Built::group(g, "", Item::Folder, Vec::new()));
                    level.len() - 1
                }
            };
            level = level[i].kids_mut();
        }
        level.push(Built::leaf(
            &format!("{} {}", r.method, name),
            &r.url,
            Item::Request {
                path: r.path.clone(),
            },
        ));
    }
    Ok(top)
}

/// The auth a request's `http show --json` says will produce a bearer
/// token: its token preset, or an `Authorization: Bearer …` header (the
/// value is masked and never kept). None: no token from this request.
pub fn token_auth(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    if let Some(p) = v.get("preset").and_then(Value::as_str) {
        return Some(format!("preset {p}"));
    }
    let bearer = v
        .get("headers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|h| {
            let pair = h.as_array();
            let name = pair.and_then(|p| p.first()).and_then(Value::as_str);
            let val = pair.and_then(|p| p.get(1)).and_then(Value::as_str);
            name.is_some_and(|n| n.eq_ignore_ascii_case("authorization"))
                && val.is_some_and(|v| v.trim_start().to_lowercase().starts_with("bearer"))
        });
    bearer.then(|| "bearer".to_string())
}

/// `http token <path> --json`: the expiry and source, and the token
/// itself (the caller copies it and drops it; it is never shown or logged).
pub fn token(json: &str) -> Result<(String, TokenInfo), String> {
    #[derive(Deserialize)]
    struct T {
        token: String,
        source: String,
        #[serde(default)]
        expires_at: i64,
    }
    let t: T = serde_json::from_str(json).map_err(|e| format!("http token: {e}"))?;
    Ok((
        t.token,
        TokenInfo {
            source: t.source,
            expires_at: t.expires_at,
        },
    ))
}

/// A token's hint: `expires in 54m · cache`, `expired · fetched`, `no
/// expiry known · request`.
pub fn token_hint(info: &TokenInfo, now: i64) -> String {
    let when = if info.expires_at <= 0 {
        "no expiry known".to_string()
    } else if info.expires_at <= now {
        "expired".to_string()
    } else {
        let left = info.expires_at - now;
        if left < 3600 {
            format!("expires in {}m", (left + 59) / 60)
        } else {
            format!("expires in {}h {}m", left / 3600, (left % 3600) / 60)
        }
    };
    format!("{when} · {}", info.source)
}

/// `http curl <path> --json`: `{"command": …}`.
pub fn curl(json: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("http curl: {e}"))?;
    v.get("command")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "http curl: no command in its output".into())
}

#[derive(Deserialize)]
struct Note {
    id: String,
    title: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    updated: String,
    #[serde(default)]
    updated_at: i64,
}

fn note_row(n: &Note, hint: String) -> Built {
    let title = if n.title.trim().is_empty() {
        "(untitled)"
    } else {
        n.title.trim()
    };
    Built::leaf(title, &hint, Item::Note { id: n.id.clone() })
}

fn note_hint(n: &Note) -> String {
    let mut parts = Vec::new();
    if n.pinned {
        parts.push("pinned".to_string());
    }
    if !n.category.is_empty() {
        parts.push(n.category.clone());
    }
    if !n.updated.is_empty() {
        parts.push(n.updated.clone());
    }
    parts.join("  ")
}

/// `notes ls -n 0 --json`: the category tree (`a/b/c` → nested groups,
/// alphabetical), then the notes with no category at this level; notes
/// pinned first, then newest.
pub fn notes_tree(json: &str) -> Result<Vec<Built>, String> {
    let mut notes: Vec<Note> = serde_json::from_str(json).map_err(|e| format!("notes ls: {e}"))?;
    notes.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then(b.updated_at.cmp(&a.updated_at))
    });
    #[derive(Default)]
    struct Cat {
        subs: BTreeMap<String, Cat>,
        notes: Vec<Built>,
    }
    let mut root = Cat::default();
    for n in &notes {
        let mut at = &mut root;
        for part in n
            .category
            .split('/')
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            at = at.subs.entry(part.to_string()).or_default();
        }
        at.notes.push(note_row(n, note_hint(n)));
    }
    fn build(c: Cat) -> Vec<Built> {
        let mut out: Vec<Built> = c
            .subs
            .into_iter()
            .map(|(name, sub)| Built::group(&name, "", Item::Category, build(sub)))
            .collect();
        out.extend(c.notes);
        out
    }
    Ok(build(root))
}

/// `notes search <q> [--related] --json`: note rows, best first, with the
/// snippet (text search) or the score (related) as the hint.
pub fn note_hits(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Hit {
        id: String,
        title: String,
        #[serde(default)]
        category: String,
        #[serde(default)]
        snippet: Option<String>,
        #[serde(default)]
        score: Option<f64>,
    }
    let hits: Vec<Hit> = serde_json::from_str(json).map_err(|e| format!("notes search: {e}"))?;
    Ok(hits
        .into_iter()
        .map(|h| {
            let mut hint = match (&h.snippet, h.score) {
                (Some(s), _) => one_line(s),
                (None, Some(s)) => format!("{s:.2}"),
                (None, None) => String::new(),
            };
            if !h.category.is_empty() {
                hint = format!("{}  {hint}", h.category);
            }
            let n = Note {
                id: h.id,
                title: h.title,
                category: h.category,
                pinned: false,
                updated: String::new(),
                updated_at: 0,
            };
            note_row(&n, hint)
        })
        .collect())
}

/// The last path segment of a root (`/Users/me/source/python` → `python`):
/// the name `kg show repo:path#symbol` wants.
pub fn repo_name(root: &str) -> &str {
    root.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(root)
}

/// `kg search <q> --json`: one row per hit, the symbol (or the path for a
/// chunk without one), hint `kind  repo/path:start-end  score`.
pub fn kg_hits(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Hit {
        repo: String,
        path: String,
        start: u32,
        end: u32,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        symbol: Option<String>,
        #[serde(default)]
        score: f64,
        #[serde(default)]
        snippet: String,
    }
    let hits: Vec<Hit> = serde_json::from_str(json).map_err(|e| format!("kg search: {e}"))?;
    Ok(hits
        .into_iter()
        .map(|h| {
            let name = repo_name(&h.repo).to_string();
            let at = format!("{name}/{}:{}-{}", h.path, h.start, h.end);
            let kind = h.kind.clone().unwrap_or_else(|| "chunk".into());
            let text = h.symbol.clone().unwrap_or_else(|| h.path.clone());
            Built::leaf(
                &text,
                &format!("{kind}  {at}  {:.2}", h.score),
                Item::Hit {
                    file: format!("{}/{}", h.repo.trim_end_matches('/'), h.path),
                    line: h.start,
                    show: h.symbol.map(|s| format!("{name}:{}#{s}", h.path)),
                    snippet: h.snippet,
                },
            )
        })
        .collect())
}

/// `kg symbol <name> --json`: where it is declared.
pub fn kg_symbols(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Sym {
        repo: String,
        path: String,
        start: u32,
        end: u32,
        #[serde(default)]
        kind: String,
        qualname: String,
        #[serde(default)]
        signature: String,
    }
    let syms: Vec<Sym> = serde_json::from_str(json).map_err(|e| format!("kg symbol: {e}"))?;
    Ok(syms
        .into_iter()
        .map(|s| {
            let name = repo_name(&s.repo).to_string();
            Built::leaf(
                &s.qualname,
                &format!("{}  {name}/{}:{}-{}", s.kind, s.path, s.start, s.end),
                Item::Hit {
                    file: format!("{}/{}", s.repo.trim_end_matches('/'), s.path),
                    line: s.start,
                    show: Some(format!("{name}:{}#{}", s.path, s.qualname)),
                    snippet: s.signature,
                },
            )
        })
        .collect())
}

/// `kg hub --all --json`: one row per indexed repo.
pub fn kg_hubs(json: &str) -> Result<Vec<Built>, String> {
    let v: Vec<Value> = serde_json::from_str(json).map_err(|e| format!("kg hub: {e}"))?;
    Ok(v.iter()
        .filter_map(|h| {
            let root = h.get("root")?.as_str()?.to_string();
            let name = h
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(repo_name(&root))
                .to_string();
            let mut hint = Vec::new();
            if let Some(p) = h.get("package").and_then(Value::as_str) {
                hint.push(p.to_string());
            }
            if let Some(n) = h.get("symbols").and_then(Value::as_u64) {
                hint.push(format!("{n} symbols"));
            }
            hint.push(root.clone());
            Some(Built::leaf(&name, &hint.join("  "), Item::Hub { root }))
        })
        .collect())
}

/// `kg deps --json`: `[{from, to, from_name, to_name}]`.
pub fn kg_deps(json: &str) -> Result<Vec<Built>, String> {
    let v: Vec<Value> = serde_json::from_str(json).map_err(|e| format!("kg deps: {e}"))?;
    let s = |e: &Value, k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(v.iter()
        .map(|e| {
            let text = format!("{} -> {}", s(e, "from_name"), s(e, "to_name"));
            let hint = format!("{} -> {}", s(e, "from"), s(e, "to"));
            let item = Item::Dep {
                text: format!("{text}\n{hint}"),
            };
            Built::leaf(&text, &hint, item)
        })
        .collect())
}

/// `kg roots --json`: `[{root, indexed}]`.
pub fn kg_roots(json: &str) -> Result<Vec<(String, bool)>, String> {
    let v: Vec<Value> = serde_json::from_str(json).map_err(|e| format!("kg roots: {e}"))?;
    Ok(v.iter()
        .filter_map(|r| {
            Some((
                r.get("root")?.as_str()?.to_string(),
                r.get("indexed").and_then(Value::as_bool).unwrap_or(false),
            ))
        })
        .collect())
}

/// `db list` (text; it has no `--json`): one row per table, hint rows and
/// size. The whole output is the detail of every row.
pub fn db_tables(text: &str) -> Vec<Built> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // The tables end at `total (N tables)`; the index lines follow.
        if cols.first() == Some(&"total") {
            break;
        }
        if cols.len() < 4 || cols[0] == "TABLE" {
            continue;
        }
        // name, rows, size number, size unit, then an optional `(config)`.
        if cols[1].parse::<u64>().is_err() {
            continue;
        }
        let mut hint = format!("{} rows  {} {}", cols[1], cols[2], cols[3]);
        if let Some(extra) = cols.get(4) {
            hint.push_str("  ");
            hint.push_str(extra);
        }
        out.push(Built::leaf(
            cols[0],
            &hint,
            Item::DbTable {
                raw: text.to_string(),
            },
        ));
    }
    out
}

/// `kludge profile list` (text): `(name, hint)` per profile, and the one
/// marked `([profiles] active)`.
pub fn profiles(text: &str) -> (Vec<(String, String)>, Option<String>) {
    let mut out = Vec::new();
    let mut active = None;
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let Some(name) = cols.first() else { continue };
        let is_active = line.contains("[profiles] active");
        if is_active {
            active = Some(name.to_string());
        }
        let hint = match (cols.get(1), cols.get(2)) {
            (Some(h), Some(e)) => format!("{h} http · {e} env"),
            _ => String::new(),
        };
        out.push((name.to_string(), hint));
    }
    (out, active)
}

/// `cloud s3 ls --json`: `[{name, created}]`.
pub fn s3_buckets(json: &str) -> Result<Vec<Built>, String> {
    let v: Vec<Value> = serde_json::from_str(json).map_err(|e| format!("s3 ls: {e}"))?;
    Ok(v.iter()
        .filter_map(|b| {
            let name = b.get("name")?.as_str()?.to_string();
            let created = b.get("created").and_then(Value::as_str).unwrap_or("");
            Some(Built::lazy(
                &name,
                created,
                Item::Bucket { name: name.clone() },
            ))
        })
        .collect())
}

/// `cloud s3 ls <bucket>[/<prefix>] --json`: prefixes (`{type: prefix,
/// key}`) descend, objects (`{type: object, key, size, modified}`) are
/// leaves; both are shown without the prefix they are under.
pub fn s3_page(json: &str, bucket: &str, prefix: &str) -> Result<Vec<Built>, String> {
    let v: Vec<Value> = serde_json::from_str(json).map_err(|e| format!("s3 ls: {e}"))?;
    let mut out = Vec::new();
    for o in &v {
        let Some(key) = o.get("key").and_then(Value::as_str) else {
            continue;
        };
        let short = key.strip_prefix(prefix).unwrap_or(key);
        if o.get("type").and_then(Value::as_str) == Some("prefix") {
            out.push(Built::lazy(
                short,
                "",
                Item::S3Prefix {
                    bucket: bucket.to_string(),
                    prefix: key.to_string(),
                },
            ));
        } else {
            let size = o.get("size").and_then(Value::as_u64).unwrap_or(0);
            let modified = o.get("modified").and_then(Value::as_str).unwrap_or("");
            out.push(Built::leaf(
                short,
                &format!("{}  {modified}", human_size(size)),
                Item::S3Key {
                    bucket: bucket.to_string(),
                    key: key.to_string(),
                },
            ));
        }
    }
    Ok(out)
}

/// `cloud s3 get <bucket/key> --json`: the body when it is text.
pub fn s3_body(json: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("s3 get: {e}"))?;
    match v.get("body").and_then(Value::as_str) {
        Some(b) => Ok(b.to_string()),
        None => Err("not text (the object is not UTF-8); use `kludge cloud s3 get -o`".into()),
    }
}

/// A JSON array of strings (`ddb ls`, `valkey keys`, `vault ls`).
pub fn strings(json: &str, what: &str) -> Result<Vec<String>, String> {
    serde_json::from_str(json).map_err(|e| format!("{what}: {e}"))
}

/// `cloud ddb scan <table> -n 50 --json`: one row per item, named by its
/// key-like fields (`pk`, `sk`, `id`, … else the first two), detail the
/// item pretty-printed.
pub fn ddb_items(json: &str) -> Result<Vec<Built>, String> {
    let v: Vec<Value> = serde_json::from_str(json).map_err(|e| format!("ddb scan: {e}"))?;
    const KEYS: [&str; 6] = ["pk", "sk", "id", "PK", "SK", "Id"];
    Ok(v.iter()
        .map(|item| {
            let obj = item.as_object();
            let mut fields: Vec<(String, String)> = obj
                .map(|o| {
                    KEYS.iter()
                        .filter_map(|k| o.get(*k).map(|v| (k.to_string(), scalar(v))))
                        .collect()
                })
                .unwrap_or_default();
            if fields.is_empty() {
                fields = obj
                    .map(|o| {
                        o.iter()
                            .take(2)
                            .map(|(k, v)| (k.clone(), scalar(v)))
                            .collect()
                    })
                    .unwrap_or_default();
            }
            let text = fields
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("  ");
            let pretty = serde_json::to_string_pretty(item).unwrap_or_default();
            Built::leaf(&text, "", Item::DynamoRow { json: pretty })
        })
        .collect())
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `1.5 KiB`, `12 B`.
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Text with ANSI colour codes removed (Kludge's error reports are coloured).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// What a failed call said, cleaned: ANSI codes gone, and for a coloured
/// report (`Error:` / `0: <message>` / `Location:` …) only the message
/// lines. The error row shows the first line, the detail view all of it.
pub fn error_text(stderr: &str) -> String {
    let clean = strip_ansi(stderr);
    let mut lines: Vec<String> = Vec::new();
    for line in clean.lines() {
        let t = line.trim();
        if t.is_empty() || t == "Error:" {
            continue;
        }
        if t.starts_with("Location:") || t.starts_with("Backtrace omitted") {
            break;
        }
        let t = t
            .split_once(": ")
            .filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit()))
            .map_or(t, |(_, rest)| rest);
        lines.push(t.to_string());
    }
    if lines.is_empty() {
        "failed".into()
    } else {
        lines.join("\n")
    }
}

/// The arguments of a `Run` verb (`kg show <arg>`, …).
pub fn run_args(verb: RunVerb, arg: &str) -> Vec<String> {
    vec!["kg".into(), verb.word().into(), arg.to_string()]
}

/// The first 200 characters of `t` on one line.
pub fn one_line(t: &str) -> String {
    t.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::BuiltKids;
    use super::*;

    const HTTP_LS: &str = include_str!("../testdata/kludge-http-ls.json");
    const NOTES_LS: &str = include_str!("../testdata/kludge-notes-ls.json");
    const KG_SEARCH: &str = include_str!("../testdata/kludge-kg-search.json");
    const KG_SYMBOL: &str = include_str!("../testdata/kludge-kg-symbol.json");
    const KG_HUB: &str = include_str!("../testdata/kludge-kg-hub.json");
    const KG_ROOTS: &str = include_str!("../testdata/kludge-kg-roots.json");
    const DB_LIST: &str = include_str!("../testdata/kludge-db-list.txt");
    const PROFILES: &str = include_str!("../testdata/kludge-profile-list.txt");
    const NO_CREDS: &str = include_str!("../testdata/kludge-no-credentials.txt");
    const NOTES_RELATED: &str = include_str!("../testdata/kludge-notes-related.json");
    const NOTES_SEARCH: &str = include_str!("../testdata/kludge-notes-search.json");

    fn texts(b: &[Built]) -> Vec<&str> {
        b.iter().map(|b| b.text.as_str()).collect()
    }

    fn kids(b: &Built) -> &[Built] {
        match &b.kids {
            BuiltKids::Static(k) => k,
            _ => &[],
        }
    }

    #[test]
    fn the_http_tree_splits_paths_with_spaces_and_parentheses() {
        let t = http_tree(HTTP_LS).unwrap();
        assert_eq!(
            texts(&t),
            [
                "cfaas-aws (REAL AWS - costs money - the AWS step only)",
                "cfaas-local (no AWS)",
                "MyTestCollection"
            ]
        );
        let local = &t[1];
        assert_eq!(
            texts(kids(local)),
            ["agentcore-addition", "bedrock-sim-addition"]
        );
        let add = &kids(local)[0];
        assert_eq!(kids(add)[0].text, "GET ping");
        assert_eq!(kids(add)[0].hint, "{{agentcoreAddition}}/ping");
        assert_eq!(
            kids(add)[0].item,
            Item::Request {
                path: "cfaas-local (no AWS)/agentcore-addition/ping".into()
            }
        );
        assert_eq!(kids(add)[1].text, "POST invoke 2 + 3");
        // A request straight under its collection.
        assert_eq!(texts(kids(&t[2])), ["GET Testrequest"]);
        assert!(http_tree("not json").is_err());
    }

    #[test]
    fn notes_make_a_category_tree_pinned_first_then_newest() {
        let t = notes_tree(NOTES_LS).unwrap();
        // Categories (alphabetical), then the uncategorised notes.
        assert_eq!(
            texts(&t),
            [
                "repos",
                "work",
                "Added: pinned, old",
                "Test",
                "# Rust — codelldb"
            ]
        );
        assert_eq!(t[2].hint, "pinned  2026-05-29 08:00");
        let work = &t[1];
        assert_eq!(texts(kids(work)), ["projects"]);
        let x = &kids(&kids(work)[0])[0];
        assert_eq!(x.text, "X");
        assert_eq!(texts(kids(x)), ["Added: nested category"]);
        assert_eq!(
            kids(&t[0])[0].item,
            Item::Note {
                id: "hub-806b6c43eec79981".into()
            }
        );
        assert_eq!(kids(&t[0])[0].hint, "repos  2026-10-22 20:43");
    }

    #[test]
    fn note_search_hits_show_the_snippet_or_the_score() {
        let text = note_hits(NOTES_SEARCH).unwrap();
        assert_eq!(texts(&text), ["repo: python", "# Rust — codelldb"]);
        assert!(
            text[0]
                .hint
                .starts_with("repos  Generated from the code index")
        );
        let related = note_hits(NOTES_RELATED).unwrap();
        assert_eq!(related.len(), 3);
        assert_eq!(related[0].hint, "repos  0.62");
        assert_eq!(related[2].hint, "0.41");
    }

    #[test]
    fn kg_hits_name_the_symbol_or_the_path() {
        let h = kg_hits(KG_SEARCH).unwrap();
        assert_eq!(texts(&h), ["main", "main.py"]);
        assert_eq!(h[0].hint, "function  python/main.py:20-28  0.62");
        assert_eq!(h[1].hint, "chunk  python/main.py:31-32  0.70");
        let Item::Hit {
            file, line, show, ..
        } = &h[0].item
        else {
            panic!("a hit")
        };
        assert_eq!(
            (file.as_str(), *line, show.as_deref()),
            (
                "/Users/vgupta/source/python/main.py",
                20,
                Some("python:main.py#main")
            )
        );
        assert!(matches!(&h[1].item, Item::Hit { show: None, .. }));
        let s = kg_symbols(KG_SYMBOL).unwrap();
        assert_eq!(texts(&s), ["main"]);
        assert_eq!(s[0].hint, "function  python/main.py:20-28");
        let hubs = kg_hubs(KG_HUB).unwrap();
        assert_eq!(texts(&hubs), ["python"]);
        assert_eq!(
            hubs[0].hint,
            "debug-demo  3 symbols  /Users/vgupta/source/python"
        );
        assert_eq!(
            kg_roots(KG_ROOTS).unwrap(),
            [("/Users/vgupta/source/python".to_string(), true)]
        );
        assert!(kg_deps("[]").unwrap().is_empty());
        let d = kg_deps(r#"[{"from":"/a/x","to":"/a/y","from_name":"x","to_name":"y"}]"#).unwrap();
        assert_eq!(
            (d[0].text.as_str(), d[0].hint.as_str()),
            ("x -> y", "/a/x -> /a/y")
        );
    }

    #[test]
    fn db_list_rows_and_profiles() {
        let t = db_tables(DB_LIST);
        assert_eq!(t.len(), 20, "{:?}", texts(&t));
        assert_eq!(t[0].text, "coder/index/chunks");
        assert_eq!(t[0].hint, "756 rows  4.5 MiB");
        assert_eq!(t[2].hint, "3 rows  13.1 KiB  (config)");
        let (p, active) = profiles(PROFILES);
        assert_eq!(
            p.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["local", "dev", "qa", "prod", "sandbox"]
        );
        assert_eq!(p[4].1, "13 http · 9 env");
        assert_eq!(active.as_deref(), Some("local"));
    }

    /// Shapes from Kludge's `cloud_cmd/quick.rs` (5.16.2): this machine has
    /// no AWS login, so these are written from its `json!` calls.
    #[test]
    fn cloud_shapes() {
        let b = s3_buckets(r#"[{"name":"logs","created":"2026-01-02T03:04:05Z"}]"#).unwrap();
        assert_eq!(
            (b[0].text.as_str(), b[0].hint.as_str()),
            ("logs", "2026-01-02T03:04:05Z")
        );
        assert!(matches!(b[0].kids, BuiltKids::Lazy));
        let page = s3_page(
            r#"[{"type":"prefix","key":"app/2026/"},
                {"type":"object","key":"app/readme.txt","size":1536,"modified":"2026-10-01","etag":"x"}]"#,
            "logs",
            "app/",
        )
        .unwrap();
        assert_eq!(texts(&page), ["2026/", "readme.txt"]);
        assert_eq!(page[1].hint, "1.5 KiB  2026-10-01");
        assert_eq!(
            page[0].item,
            Item::S3Prefix {
                bucket: "logs".into(),
                prefix: "app/2026/".into()
            }
        );
        assert_eq!(s3_body(r#"{"body":"hi","size":2}"#).unwrap(), "hi");
        assert!(s3_body(r#"{"body_base64":"AAE=","size":2}"#).is_err());
        assert_eq!(strings(r#"["t1","t2"]"#, "ddb ls").unwrap(), ["t1", "t2"]);
        let items =
            ddb_items(r#"[{"pk":"user#1","sk":"profile","name":"A"},{"a":1,"b":true,"c":3}]"#)
                .unwrap();
        assert_eq!(texts(&items), ["pk=user#1  sk=profile", "a=1  b=true"]);
    }

    #[test]
    fn errors_are_one_clean_message() {
        let e = error_text(NO_CREDS);
        assert!(
            e.starts_with("cloud s3 ls: profile local has no AWS credentials"),
            "{e}"
        );
        assert_eq!(e.lines().count(), 1);
        let eyre = "Error: \n   0: \u{1b}[91mcloud: unknown or malformed subcommand - see above\u{1b}[0m\n\nLocation:\n   \u{1b}[35mcrates/x.rs\u{1b}[0m:669\n";
        assert_eq!(
            error_text(eyre),
            "cloud: unknown or malformed subcommand - see above"
        );
        assert_eq!(error_text(""), "failed");
    }

    #[test]
    fn tokens_are_read_but_never_kept_in_a_hint() {
        assert_eq!(
            token_auth(r#"{"preset":"okta","headers":[]}"#).as_deref(),
            Some("preset okta")
        );
        assert_eq!(
            token_auth(r#"{"preset":null,"headers":[["Authorization","Bearer ****"]]}"#).as_deref(),
            Some("bearer")
        );
        assert_eq!(
            token_auth(r#"{"preset":null,"headers":[["Content-Type","x"]]}"#),
            None
        );
        let (tok, info) =
            token(r#"{"token":"abc","source":"cache","expires_at":1000,"preset":null}"#).unwrap();
        assert_eq!(tok, "abc");
        let hint = token_hint(&info, 1000 - 54 * 60 + 10);
        assert_eq!(hint, "expires in 54m · cache");
        assert!(!hint.contains("abc"));
        assert_eq!(token_hint(&info, 2000), "expired · cache");
        assert_eq!(
            token_hint(
                &TokenInfo {
                    source: "request".into(),
                    expires_at: 0
                },
                5
            ),
            "no expiry known · request"
        );
        assert_eq!(curl(r#"{"command":"curl x"}"#).unwrap(), "curl x");
    }
}
