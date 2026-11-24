//! Kludge's CLI output (5.16.2, measured 2026-10-29) turned into menu
//! levels. Every parser is pure; the fixtures under `../testdata/` are
//! real output from this machine, except the 3.8.0 verbs (`http presets`,
//! `http token --preset`, `cloud login`), written from the shapes Kludge
//! 5.18.0 announced, with fake values; `kludge-old-*.txt` are what 5.17.0
//! says to them. 3.9.0: `http import` and `http run` output measured
//! against a scratch store with 5.18.0; the profile verbs (`profile
//! show/set/unset`, planned for 5.19.0) from their announced shapes, with
//! fake values, and `kludge-old-profile.txt` what 5.18.0 says to them.
//! 3.10.0: `db rows` and `db get` measured with Kludge 6.2.0 on a scratch
//! store holding only fake values; `kludge-old-db-*.txt` what 6.0.1 says.
//! 3.11.0: `http ls` and `http import`'s form flags measured with 6.3.1
//! and 6.4.0 on a scratch store, fake values only.
//! 3.11.1: the search verbs' stderr notes (`nothing matches`, an embedder
//! that does not answer) and what 6.6.0 says to `ask` and `embeddings
//! check` measured on a scratch store with fake notes and a scratch repo;
//! a dimension mismatch, a missing model, `vectors unavailable` and
//! `kludge ask --json` written from the shapes kludge-99 announced, with
//! fake values.
//! 3.12.1: Kludge 6.8.0 measured on a scratch store (fake notes, a fake
//! code root, ollama's nomic-embed-text, then llama3.2:1b to make a real
//! mismatch, then a bundled model that is not there): `vectors
//! unavailable: …; text matches only`, `embeddings check` (text and
//! `--json`: ok, mismatch, failed), `server status` before, during and
//! after a re-embed, `db list` with each vector table's dim and model.
//! `kludge-embeddings-check-assumed.json` (a table written before 6.8.0)
//! is built from kludge-99's field rules.
//! 3.14.0: Kludge 6.10.0's `kludge ask` measured on a scratch store
//! (fake notes, fake code, one localhost HTTP send; the echo agent and a
//! local llama3.2:1b): its `--json` events, `--help`, the no-agent
//! failure, the stderr notes, the usage error. `kludge-ask.jsonl` keeps
//! the real source and done lines; its text chunks were rewritten (the
//! echo agent prints the whole prompt back). Kludge 6.11.0 on the same
//! store: `server status --json` idle, re-embedding and off, `embeddings
//! check --json` while the server re-embeds, the searches' fallback rows
//! (`"vectors": false`), `db list` during a re-embed.
//! 3.14.3: Kludge 6.12.0 on a scratch store (fake secrets, sends to a
//! throwaway localhost server): `http history show` masked and revealed
//! (text and JSON), the list's masked snippets, `http show`, `ask
//! --dry-run --json` (ok, chat default, no agent, missing agent) and its
//! plain form, `config export`'s stderr, an ask whose code sources carry
//! `root`.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::{Built, BuiltKids, Item, RunVerb, TokenInfo};

/// What an older Kludge's usage error turns into.
pub const NEEDS_NEWER: &str = "needs a newer Kludge (update Kludge)";

/// `kludge http ls --json`: `[{method, path, url}]`, `path` =
/// `collection/folder/…/name`; Kludge 6.4.0 adds
/// `collection`, `folder` (`a/b`, null at the collection's top) and
/// `name`. Collections, then folders, then requests, all in the order
/// the listing gives them (Kludge's tree order).
///
/// 3.11.0: a name can hold `/` (`POST /v1/orders`, what Kludge calls an
/// imported `curl -X POST …/v1/orders`), so the tree is built from the
/// fields and `path` is never split when they are there. Without them
/// (6.3.1 and older) `path_parts` guesses.
pub fn http_tree(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Req {
        method: String,
        path: String,
        #[serde(default)]
        url: String,
        #[serde(default)]
        collection: Option<String>,
        #[serde(default)]
        folder: Option<String>,
        #[serde(default)]
        name: Option<String>,
    }
    let reqs: Vec<Req> = serde_json::from_str(json).map_err(|e| format!("http ls: {e}"))?;
    let mut top: Vec<Built> = Vec::new();
    for r in reqs {
        let (groups, name) = match (&r.collection, &r.name) {
            (Some(c), Some(n)) => {
                let mut g = vec![c.clone()];
                if let Some(f) = r.folder.as_deref().filter(|f| !f.is_empty()) {
                    g.extend(f.split('/').map(str::to_string));
                }
                (g, n.clone())
            }
            _ => path_parts(&r.path, &r.method).ok_or("http ls: an empty path")?,
        };
        let mut level = &mut top;
        for depth in 0..groups.len() {
            let g = &groups[depth];
            let i = match level
                .iter()
                .position(|b| matches!(b.item, Item::Folder { .. }) && b.text == *g)
            {
                Some(i) => i,
                None => {
                    // What `http run` takes: `collection[/folder…]`.
                    let path = groups[..=depth].join("/");
                    level.push(Built::group(g, "", Item::Folder { path }, Vec::new()));
                    level.len() - 1
                }
            };
            level = level[i].kids_mut();
        }
        level.push(Built::leaf(
            &request_text(&r.method, &name),
            &r.url,
            Item::Request {
                path: r.path.clone(),
            },
        ));
    }
    Ok(top)
}

/// A request row: `METHOD name`, or the name alone when it starts with
/// its method already (`POST /v1/orders`).
pub fn request_text(method: &str, name: &str) -> String {
    if starts_with_method(name, method) {
        name.to_string()
    } else {
        format!("{method} {name}")
    }
}

/// `s` starts with `method` (as Kludge writes it, in capitals) and a
/// space.
fn starts_with_method(s: &str, method: &str) -> bool {
    !method.is_empty()
        && s.strip_prefix(method)
            .is_some_and(|rest| rest.starts_with(' '))
}

/// The groups (collection, folders) and the name of an `http ls` path
/// that has no `collection`/`name` fields (Kludge 6.3.1 and older). The
/// first segment is the collection; the name starts at the first later
/// segment that starts with the request's method and a space (`POST
/// /v1/orders` splits into `POST ` / `v1` / `orders`) or is empty (a name
/// `/v1/orders`); else it is the last segment, as before. A name like
/// `reset a/b` still reads as folder `reset a` and name `b`: only the
/// fields tell.
fn path_parts(path: &str, method: &str) -> Option<(Vec<String>, String)> {
    let segs: Vec<&str> = path.split('/').collect();
    if segs.len() < 2 {
        let name = segs.first().filter(|s| !s.is_empty())?;
        return Some((Vec::new(), name.to_string()));
    }
    let at = (1..segs.len())
        .find(|&i| segs[i].is_empty() || starts_with_method(segs[i], method))
        .unwrap_or(segs.len() - 1);
    let groups = segs[..at].iter().map(|s| s.to_string()).collect();
    Some((groups, segs[at..].join("/")))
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

/// `expires in 54m`, `expires in 2h 5m`, `expired`, or `none` (0 or
/// less: no expiry known).
pub fn expiry_words(expires_at: i64, now: i64, none: &str) -> String {
    if expires_at <= 0 {
        none.to_string()
    } else if expires_at <= now {
        "expired".to_string()
    } else {
        let left = expires_at - now;
        if left < 3600 {
            format!("expires in {}m", (left + 59) / 60)
        } else {
            format!("expires in {}h {}m", left / 3600, (left % 3600) / 60)
        }
    }
}

/// One of `http presets --json`: a token preset of the profile.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Preset {
    pub prefix: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub grant: String,
    #[serde(default)]
    pub host: String,
    /// 0: no token cached.
    #[serde(default, deserialize_with = "int_or_null")]
    pub expires_at: i64,
}

fn int_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(Option::<i64>::deserialize(d)?.unwrap_or(0))
}

/// `http presets --json`: `[{prefix, name, grant, host, expires_at}]`.
pub fn presets(json: &str) -> Result<Vec<Preset>, String> {
    serde_json::from_str(json).map_err(|e| format!("http presets: {e}"))
}

/// A preset's hint: `expires in 54m · client_credentials · host`, or `no
/// token cached · …`; a fetch in this open (`fetched`) knows better than
/// the listing.
pub fn preset_hint(p: &Preset, fetched: Option<&TokenInfo>, now: i64) -> String {
    let at = fetched.map_or(p.expires_at, |i| i.expires_at);
    let when = match fetched {
        Some(_) => expiry_words(at, now, "no expiry known"),
        None => expiry_words(at, now, "no token cached"),
    };
    [when.as_str(), p.grant.as_str(), p.host.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `cloud login [profile] --json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Login {
    pub profile: String,
    /// `stored`, `login` or `static`.
    pub source: String,
    #[serde(default, deserialize_with = "int_or_null")]
    pub expires_at: i64,
    #[serde(default)]
    pub vault: Option<VaultLogin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct VaultLogin {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub lease_secs: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

pub fn login(json: &str) -> Result<Login, String> {
    serde_json::from_str(json).map_err(|e| format!("cloud login: {e}"))
}

/// What the run view says after a login: `logged in: dev · stored ·
/// expires in 54m` (`static keys` for static ones), then a vault line
/// when the answer has one.
pub fn login_lines(l: &Login, now: i64) -> Vec<String> {
    let mut first = format!("logged in: {}", l.profile);
    if l.source == "static" {
        first.push_str(" · static keys");
    } else {
        first.push_str(&format!(
            " · {} · {}",
            l.source,
            expiry_words(l.expires_at, now, "no expiry known")
        ));
    }
    let mut v = vec![first];
    if let Some(vault) = &l.vault {
        v.push(match (vault.ok, vault.lease_secs, &vault.error) {
            (true, Some(s), _) => format!("vault: ok · lease {s} s"),
            (true, None, _) => "vault: ok".to_string(),
            (false, _, Some(e)) => format!("vault: failed: {}", one_line(e)),
            (false, _, None) => "vault: failed".to_string(),
        });
    }
    v
}

// Kept for its callers; they live in `sources::cli` and `sources::env`
// since 3.12.0 (Issei's source uses them too).
pub use crate::sources::cli::{error_text, needs_newer, one_line, secret_span, strip_ansi};
pub use crate::sources::env::EnvEntry;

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

/// A search hit and what Ask Kludge… tags it with (3.11.1): its kind
/// (`function`, `class`, `chunk`; empty for a note) and its score.
#[derive(Clone, Debug)]
pub struct Scored {
    pub row: Built,
    pub kind: String,
    pub score: Option<f64>,
    /// A text match where vectors were asked for (6.11.0's `"vectors":
    /// false`: the vector search failed and Kludge fell back): shown as
    /// `text`, never its score of 0.
    pub text_only: bool,
}

/// `notes search <q> [--related] --json`: note rows, best first, with the
/// snippet (text search) or the score (related) as the hint.
#[cfg(test)]
pub fn note_hits(json: &str) -> Result<Vec<Built>, String> {
    Ok(note_scored(json)?.into_iter().map(|s| s.row).collect())
}

/// `note_hits` with each hit's score.
pub fn note_scored(json: &str) -> Result<Vec<Scored>, String> {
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
        #[serde(default)]
        vectors: Option<bool>,
    }
    let hits: Vec<Hit> = serde_json::from_str(json).map_err(|e| format!("notes search: {e}"))?;
    Ok(hits
        .into_iter()
        .map(|h| {
            let text_only = h.vectors == Some(false);
            let score = h.score.filter(|_| !text_only);
            let mut hint = match (&h.snippet, score) {
                (Some(s), _) => one_line(s),
                (None, Some(s)) => format!("{s:.2}"),
                (None, None) if text_only => "text".into(),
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
            Scored {
                row: note_row(&n, hint),
                kind: String::new(),
                score,
                text_only,
            }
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
#[cfg(test)]
pub fn kg_hits(json: &str) -> Result<Vec<Built>, String> {
    Ok(kg_scored(json)?.into_iter().map(|s| s.row).collect())
}

/// `kg_hits` with each hit's kind and score.
pub fn kg_scored(json: &str) -> Result<Vec<Scored>, String> {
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
        #[serde(default)]
        vectors: Option<bool>,
        #[serde(default)]
        symbol_lines: Option<(u32, u32)>,
    }
    let hits: Vec<Hit> = serde_json::from_str(json).map_err(|e| format!("kg search: {e}"))?;
    Ok(hits
        .into_iter()
        .map(|h| {
            let name = repo_name(&h.repo).to_string();
            let at = format!("{name}/{}:{}-{}", h.path, h.start, h.end);
            let kind = h.kind.clone().unwrap_or_else(|| "chunk".into());
            let text = h.symbol.clone().unwrap_or_else(|| h.path.clone());
            let text_only = h.vectors == Some(false);
            let score = if text_only {
                "text".to_string()
            } else {
                format!("{:.2}", h.score)
            };
            let row = Built::leaf(
                &text,
                &format!("{kind}  {at}  {score}"),
                Item::Hit {
                    file: format!("{}/{}", h.repo.trim_end_matches('/'), h.path),
                    root: h.repo.trim_end_matches('/').to_string(),
                    line: h.start,
                    show: h.symbol.map(|s| format!("{name}:{}#{s}", h.path)),
                    snippet: h.snippet,
                    lit: h.symbol_lines,
                },
            );
            Scored {
                row,
                kind,
                score: (!text_only).then_some(h.score),
                text_only,
            }
        })
        .collect())
}

/// `kg symbol <name> --json`: where it is declared.
#[cfg(test)]
pub fn kg_symbols(json: &str) -> Result<Vec<Built>, String> {
    Ok(kg_symbols_scored(json)?
        .into_iter()
        .map(|s| s.row)
        .collect())
}

/// `kg_symbols` with each one's kind (a declaration has no score).
pub fn kg_symbols_scored(json: &str) -> Result<Vec<Scored>, String> {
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
            let row = Built::leaf(
                &s.qualname,
                &format!("{}  {name}/{}:{}-{}", s.kind, s.path, s.start, s.end),
                Item::Hit {
                    file: format!("{}/{}", s.repo.trim_end_matches('/'), s.path),
                    root: s.repo.trim_end_matches('/').to_string(),
                    line: s.start,
                    show: Some(format!("{name}:{}#{}", s.path, s.qualname)),
                    snippet: s.signature,
                    lit: None,
                },
            );
            Scored {
                row,
                kind: s.kind,
                score: None,
                text_only: false,
            }
        })
        .collect())
}

/// What a search verb said on stderr beside its answer, as one line (the
/// first): why it is empty (`notes search: nothing matches …`), or that
/// it fell back (`vectors unavailable: …`). None when it said nothing.
pub fn stderr_note(stderr: &str) -> Option<String> {
    if strip_ansi(stderr).trim().is_empty() {
        return None;
    }
    // 6.11.0 with the bundled model: `embeddings: loaded bundled model …
    // (N ms)` comes first, then the fallback line; the load is no note.
    error_text(stderr)
        .lines()
        .find(|l| !model_loaded(l))
        .map(str::to_string)
}

/// Kludge 7.0.0's line when its store did not open (each one line, exit
/// 1, from any verb that opens the store): the Keychain unavailable (why
/// in brackets: `no Keychain on this platform`, `keychain locked`,
/// `access denied`, `OSStatus <n>`), the store encrypted with no key in
/// this Mac's Keychain, a key that does not open it, or the one-time
/// encryption refused while an older server runs. The row's hint is the
/// line as Kludge printed it (as `error_text` shows any other), a locked
/// keychain's with what unlocks it; the refused encryption's is
/// `RESTART`. Pluck never runs `kludge server restart`, `kludge db
/// recover` or `kludge db import` itself. None for any other stderr.
pub fn store_closed(stderr: &str) -> Option<String> {
    for line in strip_ansi(stderr).lines() {
        let l = line.trim();
        let t = l.strip_prefix("kludge: ").unwrap_or(l);
        // Kludge 8.10.0 on Linux (Pluck 3.38.0): the Secret Service's
        // words for the same cases.
        if t.starts_with("the store key is in the macOS Keychain")
            || t.starts_with("the store key is in the Secret Service")
            || t.starts_with("no Secret Service (start gnome-keyring)")
        {
            if t.contains("(keychain locked)") {
                let sep = if l.ends_with('.') { " " } else { ". " };
                return Some(format!("{l}{sep}{UNLOCK}"));
            }
            return Some(l.to_string());
        }
        if t.starts_with("the store needs a one-time encryption") {
            return Some(RESTART.to_string());
        }
        // 7.1.0: a headless call (Pluck's) by a build the Keychain has not
        // allowed yet; the one prompt is the human's, in a terminal.
        if t.starts_with("this build cannot read the store key without a prompt") {
            return Some(UNLOCK_IN_TERMINAL.to_string());
        }
        if t.starts_with("the store is encrypted but this Mac's Keychain has no key for it")
            || t.starts_with("this Mac's Keychain key does not open the store")
            || t.starts_with("the store is encrypted but this machine's Secret Service has no key")
            || t.starts_with("this machine's Secret Service key does not open the store")
        {
            return Some(l.to_string());
        }
    }
    None
}

/// The hint for Kludge 7.1.0's `this build cannot read the store key
/// without a prompt` (Pluck never runs `kludge db unlock` itself).
pub const UNLOCK_IN_TERMINAL: &str = "Open a terminal and run `kludge db unlock`";
/// What fixes a locked login keychain, after Kludge's line.
pub const UNLOCK: &str = "Unlock the login keychain (or log in) and try again.";
/// The hint for a store whose one-time encryption waits on an older
/// server.
pub const RESTART: &str = "Kludge needs a restart to encrypt its store: kludge server restart";

/// Whether a failure (as `store_closed` or Kludge worded it) is a store
/// that did not open: no embeddings check is offered for it, nothing
/// more is asked of Kludge about it.
pub fn store_is_closed(e: &str) -> bool {
    e == RESTART || e == UNLOCK_IN_TERMINAL || store_closed(e).is_some()
}

/// `[kludge: ]embeddings: loaded bundled model … (N ms)`: news, not
/// trouble.
fn model_loaded(line: &str) -> bool {
    let l = line.trim();
    let l = l.strip_prefix("kludge: ").unwrap_or(l);
    l.starts_with("embeddings: loaded")
}

/// Whether a search's failure is the embedder's (a model missing, the
/// vectors at another dimension, an embedding endpoint that does not
/// answer): its row offers `kludge embeddings check`.
pub fn embed_trouble(e: &str) -> bool {
    let t = e.to_lowercase();
    ["embed", "-dim", "model", "vectors unavailable"]
        .iter()
        .any(|m| t.contains(m))
}

/// The vector tables a search reads (`kludge embeddings check`, `server
/// status` and `db list` name them).
pub const CODE_TABLE: &str = "coder/index/chunks";
pub const NOTES_TABLE: &str = "notes/items";

/// `kludge embeddings check --json` (6.8.0, one pretty-printed value; it
/// exits 1 on a mismatch or a failed probe with the same JSON): the
/// active embedder, a probe embed, each vector table against it, the
/// verdict (`ok`, `mismatch`, `failed`) and, unless ok, the fix.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct EmbedCheck {
    #[serde(default)]
    pub embedder: Embedder,
    #[serde(default)]
    pub probe: Probe,
    #[serde(default)]
    pub tables: Vec<VecTable>,
    pub verdict: String,
    #[serde(default)]
    pub fix: Option<String>,
    /// 6.11.0: whether a server answered (the check then reads its
    /// re-embed).
    #[serde(default)]
    pub server: Option<bool>,
}

/// A re-embed's progress (6.11.0): `{done, total}`.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
pub struct Progress {
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub total: u64,
}

impl Progress {
    /// `19% (77/404)`.
    pub fn words(self) -> String {
        format!(
            "{}% ({}/{})",
            pct(self.done, self.total),
            self.done,
            self.total
        )
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Embedder {
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub dim: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Probe {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub ms: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

/// A vector table: its verdict is `ok`, `empty`, `unknown` or
/// `mismatch`, and since 6.11.0 `reembedding` (the server converts it:
/// healthy, in progress, `progress` says how far); `dim`, `model` and
/// `backend` are null when Kludge does not know them (a table written
/// before 6.8.0 has no record of its model, a table being rebuilt none
/// yet).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct VecTable {
    pub table: String,
    #[serde(default)]
    pub rows: Option<u64>,
    #[serde(default)]
    pub dim: Option<u64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub progress: Option<Progress>,
}

impl EmbedCheck {
    /// The tables the server is re-embedding, with how far (6.11.0).
    pub fn reembedding(&self) -> Vec<String> {
        self.tables
            .iter()
            .filter(|t| t.verdict == "reembedding")
            .map(|t| match t.progress {
                Some(p) => format!("{} {}", t.table, p.words()),
                None => t.table.clone(),
            })
            .collect()
    }

    /// The tables written by another model.
    pub fn mismatched(&self) -> Vec<&str> {
        self.tables
            .iter()
            .filter(|t| t.verdict == "mismatch")
            .map(|t| t.table.as_str())
            .collect()
    }

    /// `ollama nomic-embed-text (768-dim)`, as Kludge writes it.
    pub fn embedder_text(&self) -> String {
        let e = &self.embedder;
        let dim = e.dim.map_or("dim unknown".into(), |d| format!("{d}-dim"));
        format!(
            "{} {} ({dim})",
            e.backend.as_deref().unwrap_or("?"),
            e.model.as_deref().unwrap_or("?")
        )
    }

    /// The verdict in a word (`ok`, `MISMATCH`, `FAILED`; 6.11.0's
    /// `re-embedding`, which is healthy, in lower case like ok).
    pub fn verdict_word(&self) -> String {
        match self.verdict.as_str() {
            "ok" => "ok".into(),
            "reembedding" => "re-embedding".into(),
            v => v.to_uppercase(),
        }
    }

    /// The Check embeddings view, one row per line: the embedder and the
    /// probe, each table with its verdict first, the verdict, the server's
    /// re-embed when one runs (`reembed`, from `server status`), the fix.
    pub fn lines(&self, reembed: Option<&str>) -> Vec<String> {
        let probe = match (&self.probe.ok, &self.probe.error) {
            (true, _) => match self.probe.ms {
                Some(ms) => format!("probe ok in {ms} ms"),
                None => "probe ok".into(),
            },
            (false, Some(e)) => format!("probe FAILED: {e}"),
            (false, None) => "probe FAILED".into(),
        };
        let mut out = vec![format!("embedder  {}, {probe}", self.embedder_text())];
        if self.tables.is_empty() {
            out.push("          (no vector tables yet)".into());
        }
        for t in &self.tables {
            let word = match t.verdict.as_str() {
                "mismatch" => "MISMATCH".to_string(),
                "reembedding" => "re-embed".to_string(),
                w => w.to_string(),
            };
            let rows = t.rows.map_or(String::new(), |r| format!("  {r} rows"));
            let dim = t.dim.map_or("dim unknown".into(), |d| format!("{d}-dim"));
            let model = t.model.as_deref().unwrap_or("model unknown");
            let detail = match (t.verdict.as_str(), t.detail.is_empty()) {
                ("reembedding", _) => match t.progress {
                    Some(p) => format!(": {}…", p.words()),
                    None => ": in progress…".into(),
                },
                (_, true) => String::new(),
                ("mismatch", false) => format!(": {}", t.detail),
                (_, false) => format!(" ({})", t.detail),
            };
            out.push(format!(
                "{word:<9} {}{rows}  {dim}  {model}{detail}",
                t.table
            ));
        }
        let verdict = match self.verdict.as_str() {
            "mismatch" => format!(
                "MISMATCH: {} written by another model",
                self.mismatched().join(", ")
            ),
            "failed" => "FAILED: the probe embed failed".into(),
            "reembedding" => format!(
                "re-embedding by the server: {}",
                self.reembedding().join(", ")
            ),
            _ => self.verdict_word(),
        };
        out.push(format!("verdict   {verdict}"));
        if self.verdict == "reembedding" {
            out.push(
                "fix       none needed: the server re-embeds by itself; check again when it ends"
                    .into(),
            );
            return out;
        }
        if let Some(r) = reembed {
            out.push(format!("server    {r}"));
        }
        match (&self.fix, reembed) {
            // The server is already at it: the fix (start it) is done.
            (Some(_), Some(_)) if self.verdict == "mismatch" => out.push(
                "fix       none needed: the server re-embeds by itself; check again when it ends"
                    .into(),
            ),
            (Some(f), _) => out.push(format!("fix       {f}")),
            (None, _) => {}
        }
        out
    }

    /// One line for `pluck doctor kludge` and Check Kludge: the verdict,
    /// the embedder and the tables written by another model (never a
    /// probe's error or a row).
    pub fn summary(&self) -> String {
        let mut s = format!("{} · {}", self.verdict_word(), self.embedder_text());
        if self.verdict == "failed" {
            s.push_str(" · the probe embed failed");
        }
        let m = self.mismatched();
        let r = self.reembedding();
        if !m.is_empty() {
            s.push_str(&format!(" · mismatched: {}", m.join(", ")));
        } else if !r.is_empty() {
            s.push_str(&format!(" · {}", r.join(", ")));
        } else {
            s.push_str(&format!(" · {} vector tables", self.tables.len()));
        }
        s
    }
}

/// `kludge embeddings check --json`'s answer (exit 0 or 1 alike).
pub fn embed_check(json: &str) -> Result<EmbedCheck, String> {
    serde_json::from_str(json.trim()).map_err(|e| format!("embeddings check: {e}"))
}

/// The text `embeddings check` of a Kludge without `--json`, as one line
/// (`MISMATCH - … · ollama llama3.2:1b (2048-dim)`); None when it holds
/// no `verdict:` line.
pub fn check_text_summary(text: &str) -> Option<String> {
    let field = |k: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(k))
            .map(str::trim)
    };
    let verdict = field("verdict:")?;
    Some(match field("embedder:") {
        Some(e) => format!("{verdict} · {e}"),
        None => verdict.to_string(),
    })
}

/// `kludge server status` (text; it has no `--json`), the parts about
/// embeddings (6.8.0): `embeddings: <backend> <model> (<dim>-dim),
/// <state>`, a line per vector table under it (`notes/items  404 rows
/// 2048-dim  llama3.2:1b  MISMATCH - re-embedding 77/404`), then the
/// re-embed's notice (`embeddings: re-embedding notes/items for
/// nomic-embed-text: 77/404`, `… re-embed waiting - <why>`, `…
/// re-embedded for …`) and the code index's (`index: re-embedding (1/1)
/// (repo)`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerStatus {
    pub running: bool,
    /// The embedder line after `embeddings: `.
    pub embedder: Option<String>,
    /// Each vector table and the end of its line (`ok`, `MISMATCH -
    /// queued`, `MISMATCH - re-embedding 77/404`, `MISMATCH - waiting: …`).
    pub tables: Vec<(String, String)>,
    /// The re-embed's notice after `embeddings: ` (none when idle).
    pub notice: Option<String>,
    /// `index: re-embedding (1/1) (repo)`, after `index: `.
    pub index: Option<String>,
}

pub fn server_status(text: &str) -> ServerStatus {
    let mut st = ServerStatus::default();
    let mut under_embedder = false;
    for raw in strip_ansi(text).lines() {
        let indent = raw.len() - raw.trim_start().len();
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("kludge server: ") {
            st.running = rest.starts_with("running");
            continue;
        }
        if under_embedder && indent >= 4 {
            if let Some(name) = line.split_whitespace().next() {
                // The table's verdict follows its model, two spaces apart.
                let tail = line.rsplit("  ").next().unwrap_or("").trim();
                let tail = match line.find("MISMATCH") {
                    Some(i) => &line[i..],
                    None => tail,
                };
                st.tables.push((name.to_string(), tail.to_string()));
            }
            continue;
        }
        under_embedder = false;
        if let Some(rest) = line.strip_prefix("embeddings: ") {
            if st.embedder.is_none() {
                st.embedder = Some(rest.to_string());
                under_embedder = true;
            } else {
                st.notice = Some(rest.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("index: ")
            && rest.starts_with("re-embedding")
        {
            st.index = Some(rest.to_string());
        }
    }
    st
}

/// `kludge server status --json` (6.11.0): the same parts as the text,
/// worded as the text words them, so the rest reads one shape. With no
/// server it is `{"server":null}` (exit 1). Never kept: `store.path`,
/// the sessions (their `cwd`). Err for anything that is not its JSON
/// (an older Kludge ignores the flag and prints its text).
pub fn server_status_json(json: &str) -> Result<ServerStatus, String> {
    let v: Value = serde_json::from_str(json.trim()).map_err(|e| format!("server status: {e}"))?;
    let obj = v.as_object().ok_or("server status: not an object")?;
    if !obj.contains_key("server") {
        return Err("server status: no `server`".into());
    }
    let mut st = ServerStatus {
        running: v["server"].is_object(),
        ..ServerStatus::default()
    };
    if !st.running {
        return Ok(st);
    }
    let str_of = |x: &Value, k: &str| x.get(k).and_then(Value::as_str).map(str::to_string);
    if let Some(e) = v.get("embeddings").filter(|e| e.is_object()) {
        let dim = e
            .get("dim")
            .and_then(Value::as_u64)
            .map_or("dim unknown".to_string(), |d| format!("{d}-dim"));
        let mut line = format!(
            "{} {} ({dim})",
            str_of(e, "backend").unwrap_or_else(|| "?".into()),
            str_of(e, "model").unwrap_or_else(|| "?".into())
        );
        if let Some(state) = str_of(e, "state") {
            line.push_str(&format!(", {state}"));
        }
        st.embedder = Some(line);
    }
    for t in v
        .get("tables")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = str_of(t, "table") else {
            continue;
        };
        let progress = t
            .get("progress")
            .and_then(|p| serde_json::from_value::<Progress>(p.clone()).ok());
        let state = str_of(t, "state");
        let tail = match (str_of(t, "verdict").as_deref(), progress, state.as_deref()) {
            (Some("reembedding"), Some(p), _) => format!("re-embedding {}/{}", p.done, p.total),
            (Some("reembedding" | "mismatch"), _, Some(s)) => format!("MISMATCH - {s}"),
            (Some("reembedding"), None, None) => "re-embedding".into(),
            (Some("mismatch"), _, None) => "MISMATCH".into(),
            (Some(v), _, _) => v.to_string(),
            (None, _, _) => String::new(),
        };
        st.tables.push((name, tail));
    }
    if let Some(r) = v.get("reembed").filter(|r| r.is_object()) {
        let state = str_of(r, "state").unwrap_or_default();
        let table = str_of(r, "table").unwrap_or_default();
        let model = str_of(r, "model").unwrap_or_default();
        let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
        st.notice = if let Some(why) = state.strip_prefix("waiting: ") {
            Some(format!("re-embed waiting - {why}"))
        } else if state == "running" || r.get("running").and_then(Value::as_bool) == Some(true) {
            Some(format!(
                "re-embedding {table} for {model}: {}/{}",
                n("done"),
                n("total")
            ))
        } else {
            None
        };
    }
    if let Some(i) = v.get("index").filter(|i| i.is_object())
        && str_of(i, "state").as_deref() == Some("reembedding")
    {
        st.index = str_of(i, "detail").map(|d| d.strip_prefix("index: ").unwrap_or(&d).to_string());
    }
    Ok(st)
}

impl ServerStatus {
    /// Whether a re-embed runs, waits or is queued (the searches then ask
    /// again after each answer, so their note follows it and goes when
    /// it ends).
    pub fn reembedding(&self) -> bool {
        self.index.is_some()
            || self
                .notice
                .as_deref()
                .is_some_and(|n| n.starts_with("re-embedding") || n.starts_with("re-embed waiting"))
            || self
                .tables
                .iter()
                .any(|(_, t)| t.starts_with("MISMATCH") || t.starts_with("re-embedding"))
    }

    /// What the server is doing about `table` (all tables when None):
    /// `re-embedding notes/items for nomic-embed-text: 19% (77/404)…`,
    /// `notes/items is queued to re-embed…`, `re-embed of notes/items
    /// waiting: …`. `index`: the code index's re-embed too (a code
    /// search's own note already says it).
    pub fn reembed_line(&self, table: Option<&str>, index: bool) -> Option<String> {
        let wanted = |t: &str| table.is_none_or(|w| w == t);
        if let Some(n) = self.notice.as_deref()
            && let Some(rest) = n.strip_prefix("re-embedding ")
            && let Some((what, count)) = rest.rsplit_once(": ")
            && wanted(what.split(" for ").next().unwrap_or(what))
        {
            return Some(match fraction(count) {
                Some((d, t)) => format!("re-embedding {what}: {}% ({d}/{t})…", pct(d, t)),
                None => format!("re-embedding {what}: {count}…"),
            });
        }
        if index
            && wanted(CODE_TABLE)
            && let Some(i) = &self.index
        {
            return Some(format!("code index: {i}…"));
        }
        for (t, state) in self.tables.iter().filter(|(t, _)| wanted(t)) {
            // 6.11.0 lists a table the server converts as `re-embedding
            // n/m`, without `MISMATCH - `.
            // The code index converting is Kludge's own note on a code
            // search (`index: re-embedding (…)`): not said twice.
            if t == CODE_TABLE && !index && state.starts_with("re-embedding") {
                continue;
            }
            if let Some(r) = state
                .strip_prefix("MISMATCH - ")
                .or_else(|| state.starts_with("re-embedding").then_some(state.as_str()))
            {
                if r == "queued" {
                    return Some(format!("{t} is queued to re-embed…"));
                }
                if let Some(why) = r.strip_prefix("waiting: ") {
                    return Some(format!("re-embed of {t} waiting: {why}"));
                }
                if let Some(count) = r.strip_prefix("re-embedding ")
                    && let Some((d, n)) = fraction(count)
                {
                    return Some(format!("re-embedding {t}: {}% ({d}/{n})…", pct(d, n)));
                }
            }
        }
        None
    }

    /// One line for `pluck doctor kludge`: running or not, the embedder,
    /// the re-embed.
    pub fn summary(&self) -> String {
        if !self.running {
            return "not running".into();
        }
        let mut s = "running".to_string();
        if let Some(e) = &self.embedder {
            s.push_str(&format!(" · embeddings {e}"));
        }
        if let Some(r) = self.reembed_line(None, true) {
            s.push_str(&format!(" · {r}"));
        }
        s
    }
}

/// `77/404` as numbers.
fn fraction(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.trim().split_once('/')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn pct(done: u64, total: u64) -> u64 {
    (done * 100).checked_div(total).unwrap_or(0)
}

/// One line of `kludge ask --json` (Kludge 6.10.0, JSONL, `type` first,
/// one object a line, flushed): a piece of the answer, a source it used,
/// the end (the agent that answered), or why it failed (the last line;
/// exit 1).
#[derive(Clone, Debug, PartialEq)]
pub enum AskEvent {
    Text(String),
    Source(AskSource),
    Done { agent: Option<String> },
    Error(String),
}

/// A source of an answer as Kludge names it: `kind` is `note`, `code` or
/// `http`; `reference` the note's title, `<root-name>:<path>:<a>-<b>`
/// (then two spaces and the symbol), or `<METHOD> <masked url>` (then two
/// spaces and `#<history id>`). `score` is a cosine for code only: a
/// note's is the neighbourhood's fused score (~0.016), an HTTP row's 0.
/// `root` (6.12.0, code only): the indexed root's absolute path.
#[derive(Clone, Debug, PartialEq)]
pub struct AskSource {
    pub kind: String,
    pub reference: String,
    pub score: Option<f64>,
    pub root: Option<String>,
}

impl AskSource {
    /// The score worth showing: code's cosine; the others' are not
    /// comparable (and never a percentage).
    pub fn shown_score(&self) -> Option<f64> {
        self.score.filter(|_| self.kind == "code")
    }
}

/// One JSONL line of `kludge ask --json`; None for anything else (a line
/// of plain text, a type it does not know).
pub fn ask_event(line: &str) -> Option<AskEvent> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    match v.get("type")?.as_str()? {
        "text" => Some(AskEvent::Text(s("text")?)),
        "source" => Some(AskEvent::Source(AskSource {
            kind: s("kind").unwrap_or_default(),
            reference: s("ref")?,
            score: v.get("score").and_then(Value::as_f64),
            root: s("root").filter(|r| !r.is_empty()),
        })),
        "done" => Some(AskEvent::Done { agent: s("agent") }),
        "error" => Some(AskEvent::Error(s("message").unwrap_or_default())),
        _ => None,
    }
}

/// A code source's ref, `<root-name>:<path>:<a>-<b>[  <symbol>]`: (root
/// name, path, first line, symbol).
pub fn code_ref(reference: &str) -> Option<(&str, &str, u32, Option<&str>)> {
    let (at, symbol) = match reference.split_once("  ") {
        Some((a, s)) if !s.trim().is_empty() => (a, Some(s.trim())),
        _ => (reference.trim_end(), None),
    };
    let (file, lines) = at.rsplit_once(':')?;
    let start = lines.split('-').next()?.trim().parse().ok()?;
    let (root, path) = file.split_once(':')?;
    (!root.is_empty() && !path.is_empty()).then_some((root, path, start, symbol))
}

/// An HTTP source's ref, `<METHOD> <url>  #<id>`: the history id.
pub fn http_ref_id(reference: &str) -> Option<&str> {
    let (_, id) = reference.rsplit_once("  #")?;
    let id = id.trim();
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

/// A source of an answer as a row to open, tagged with its kind and (code
/// only) its score: a note (`notes show <title>`: Kludge matches the title
/// first), code as a code search hit (Enter its lines, `Ctrl+Enter` the
/// file at its line in Kludge; its root is the source's own `root`
/// (6.12.0), else the one of `roots`, `kg roots`' paths, whose last part
/// is the ref's root name), an HTTP source its history entry (`http
/// history show <id>`). A code ref under no known root, or a ref Pluck
/// cannot read, is a row whose detail says so.
pub fn ask_source(src: &AskSource, roots: &[String]) -> Scored {
    let r = src.reference.as_str();
    let inert = |why: &str| Item::AskSource {
        text: format!("{r}\n\n{why}"),
    };
    let item = match src.kind.as_str() {
        "note" => Item::Note { id: r.to_string() },
        "http" => match http_ref_id(r) {
            Some(id) => Item::History { id: id.to_string() },
            None => inert("Kludge named no history entry for it."),
        },
        "code" => match code_ref(r) {
            Some((name, path, line, symbol)) => {
                let root = src
                    .root
                    .as_deref()
                    .or_else(|| {
                        roots
                            .iter()
                            .find(|root| repo_name(root) == name)
                            .map(String::as_str)
                    })
                    .map(|root| root.trim_end_matches('/'));
                match (root, symbol) {
                    (Some(root), _) => Item::Hit {
                        file: format!("{root}/{path}"),
                        root: root.to_string(),
                        line,
                        show: symbol.map(|s| format!("{name}:{path}#{s}")),
                        // Not code: its detail says where it is (3.20.0).
                        snippet: String::new(),
                        lit: None,
                    },
                    (None, Some(s)) => Item::Run {
                        verb: RunVerb::Show,
                        arg: format!("{name}:{path}#{s}"),
                    },
                    (None, None) => inert("Its root is not one `kludge kg roots` lists."),
                }
            }
            None => inert("Pluck could not read this reference."),
        },
        _ => inert("A kind of source Pluck does not know."),
    };
    Scored {
        row: Built::leaf(r, "", item),
        kind: src.kind.clone(),
        score: src.shown_score(),
        text_only: false,
    }
}

/// `ask --help` (or the error an older Kludge gives it): whether this
/// Kludge has `ask`. 6.6.0 says `unknown argument "ask"`; 6.10.0 prints
/// its usage.
pub fn ask_known(said: &str) -> bool {
    let t = strip_ansi(said).to_lowercase();
    !(t.contains("unknown argument \"ask\"")
        || t.contains("unknown subcommand")
        || t.contains("unrecognized subcommand"))
}

/// An `ask` failure in words: Kludge's message, and what to do when Pluck
/// knows (no agent configured: where to set it; a profile Kludge does not
/// have).
pub fn ask_failure(message: &str) -> String {
    let m = message.trim();
    let m = m.strip_prefix("ask: ").unwrap_or(m);
    if m.starts_with("no agent configured") {
        // Kludge's own words say what to set; where to set it is ours.
        format!("{m} (kludge config edit)")
    } else if m.starts_with("no profile") {
        format!("{m}: Kludge has no such profile; pick another under Profile")
    } else if m.is_empty() {
        "Kludge could not answer".to_string()
    } else {
        m.to_string()
    }
}

/// The agent `kludge ask --dry-run --json` (Kludge 6.12.0) says an ask
/// would use: its name, kind (`echo`, `ollama`, …) and where it was
/// chosen (`--agent`, `[search] ask_agent` or `chat default`).
#[derive(Clone, Debug, PartialEq)]
pub struct AskPlan {
    pub agent: String,
    pub kind: String,
    pub source: String,
}

impl AskPlan {
    /// `aalpaca, ollama, from chat default`.
    pub fn words(&self) -> String {
        format!("{}, {}, from {}", self.agent, self.kind, self.source)
    }
}

/// `kludge ask --dry-run --json` (6.12.0): one `plan` line (`{"type":
/// "plan", "agent": {kind, name, source}, "embedder", "budget", "k"}`,
/// exit 0), or with no agent an `error` line alone (exit 1): Some(Err) with
/// Kludge's message. None when it gave neither: a Kludge before 6.12.0
/// refuses the flag (`ask: unknown flag`, exit 2) or has no `ask`.
pub fn ask_plan(text: &str) -> Option<Result<AskPlan, String>> {
    text.lines().find_map(|line| {
        let v: Value = serde_json::from_str(line.trim()).ok()?;
        match v.get("type")?.as_str()? {
            "plan" => {
                let a = v.get("agent")?;
                let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
                Some(Ok(AskPlan {
                    agent: s("name")?,
                    kind: s("kind").unwrap_or_default(),
                    source: s("source").unwrap_or_default(),
                }))
            }
            "error" => Some(Err(v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string())),
            _ => None,
        }
    })
}

/// Whether `http history`'s stderr says Kludge masked secrets in what it
/// printed (6.12.0: `http history: secret values masked (--reveal shows
/// them)`); a note, never an error.
pub fn history_masked(stderr: &str) -> bool {
    strip_ansi(stderr).lines().any(|l| {
        l.trim_start()
            .starts_with("http history: secret values masked")
    })
}

/// `[search] ask_agent` in a Kludge config document (TOML; `config export
/// config`, or the file `KLUDGE_CONFIG_PATH` names): Some("") when it is
/// empty (the chat's default answers), None when it is not there. Only
/// that one key is read.
pub fn ask_agent(toml: &str) -> Option<String> {
    let mut in_search = false;
    for line in toml.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_search = l == "[search]";
            continue;
        }
        if !in_search {
            continue;
        }
        if let Some((k, v)) = l.split_once('=')
            && k.trim() == "ask_agent"
        {
            let v = v.split('#').next().unwrap_or("").trim();
            return Some(v.trim_matches(|c| c == '"' || c == '\'').to_string());
        }
    }
    None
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

/// `db list` (text; it has no `--json`): one level per table, its rows
/// and size as the hint; the level lists `db rows` (3.10.0). The
/// full-text indexes (`fts_*`) after `total` are not tables.
pub fn db_tables(text: &str) -> Vec<Built> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // The tables end at `total (N tables)`; the index lines follow.
        if cols.first() == Some(&"total") {
            break;
        }
        if cols.len() < 4 || cols[0] == "TABLE" || cols[0].starts_with("fts_") {
            continue;
        }
        // name, rows, size number, size unit, then what Kludge adds:
        // `(config)`, or a vector table's `(768-dim, nomic-embed-text)`
        // (6.8.0), kept whole.
        if cols[1].parse::<u64>().is_err() {
            continue;
        }
        let mut hint = format!("{} rows  {} {}", cols[1], cols[2], cols[3]);
        if cols.len() > 4 {
            hint.push_str("  ");
            hint.push_str(&cols[4..].join(" "));
        }
        out.push(Built {
            text: cols[0].to_string(),
            hint,
            item: Item::DbTable {
                name: cols[0].to_string(),
            },
            kids: BuiltKids::Query,
        });
    }
    out
}

/// Rows in a page of `db rows` (the coder index's chunks run to
/// thousands; a page stays cheap).
pub const DB_PAGE: usize = 200;

/// `db rows <table> [--prefix <key>] -n 200 [--after <key>] --json`.
pub fn db_rows_args(table: &str, prefix: &str, after: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec!["db".into(), "rows".into(), table.into()];
    if !prefix.is_empty() {
        a.extend(["--prefix".into(), prefix.into()]);
    }
    a.extend(["-n".into(), DB_PAGE.to_string()]);
    if let Some(k) = after {
        a.extend(["--after".into(), k.into()]);
    }
    a.push("--json".into());
    a
}

/// `db get <table> <key> [--reveal] --json`.
pub fn db_get_args(table: &str, key: &str, reveal: bool) -> Vec<String> {
    let mut a: Vec<String> = vec!["db".into(), "get".into(), table.into(), key.into()];
    if reveal {
        a.push("--reveal".into());
    }
    a.push("--json".into());
    a
}

/// What `--prefix` gets for the typed text: the text itself, except a
/// `hex:` prefix ending in half a byte, which goes without that digit
/// (Kludge matches a binary key by whole bytes: `hex:0` finds nothing,
/// `hex:00` finds them); `table_rows` then keeps the rows whose key
/// starts with the typed text.
pub fn db_prefix(q: &str) -> &str {
    match q.strip_prefix("hex:") {
        Some(h) if h.len() % 2 == 1 && h.chars().all(|c| c.is_ascii_hexdigit()) => {
            &q[..q.len() - 1]
        }
        _ => q,
    }
}

/// A binary key of 8 bytes that reads as microseconds since 1970 between
/// 2000 and 2100 (`http/history`'s keys, `hex:00065f6bb26479e1`): that
/// time in UTC, for the row's hint. The key itself is never changed.
pub fn time_key(key: &str) -> Option<String> {
    let h = key.strip_prefix("hex:")?;
    if h.len() != 16 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let secs = (u64::from_str_radix(h, 16).ok()? / 1_000_000) as i64;
    (946_684_800..4_102_444_800)
        .contains(&secs)
        .then(|| utc_words(secs))
}

/// `2026-11-04 04:20:19 UTC` (days to a date: Howard Hinnant's
/// `civil_from_days`).
pub fn utc_words(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// `db rows … --json` (Kludge 6.2.0, measured 2026-11-04 on a scratch
/// store): `{next, rows: [{bytes, key, masked, preview}], table}`; `next`
/// is the last key shown, for `--after`, null at the end. A key that is
/// not text reads `hex:<hex>` and goes back to Kludge as it is. The
/// preview is the masked value on one line, cut at 120 characters with
/// `...`; a `masked` one is drawn hidden all the same. The rows, and
/// `next`.
pub fn db_page(json: &str, table: &str) -> Result<(Vec<Built>, Option<String>), String> {
    #[derive(Deserialize)]
    struct Row {
        key: String,
        #[serde(default)]
        bytes: u64,
        #[serde(default)]
        preview: String,
        #[serde(default)]
        masked: bool,
    }
    #[derive(Deserialize)]
    struct Page {
        rows: Vec<Row>,
        #[serde(default)]
        next: Option<String>,
    }
    let p: Page = serde_json::from_str(json).map_err(|e| format!("db rows: {e}"))?;
    let rows = p
        .rows
        .into_iter()
        .map(|r| {
            let preview = if r.masked {
                crate::sources::mask("")
            } else {
                one_line(&r.preview)
            };
            let mut hint = human_size(r.bytes);
            if let Some(t) = time_key(&r.key) {
                hint = format!("{t} · {hint}");
            }
            if !preview.is_empty() {
                hint = format!("{hint} · {preview}");
            }
            Built::leaf(
                &r.key,
                &hint,
                Item::DbRow {
                    table: table.to_string(),
                    key: r.key.clone(),
                    masked: r.masked,
                },
            )
        })
        .collect();
    Ok((rows, p.next.filter(|k| !k.is_empty())))
}

/// `db get … --json` (Kludge 6.2.0, measured): `{bytes, key, masked,
/// table, value}`. `value` is pretty JSON when the row parses, else its
/// text (`(binary, N bytes)` when it is not UTF-8); `masked`: Kludge put
/// `********` in place of something in it, so it is never copied. With
/// something masked, stderr says `db get: secret values masked
/// (--reveal shows them)` and the exit is 0: not an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbValue {
    pub value: String,
    pub masked: bool,
    pub bytes: u64,
}

pub fn db_value(json: &str) -> Result<DbValue, String> {
    #[derive(Deserialize)]
    struct A {
        value: Value,
        #[serde(default)]
        masked: bool,
        #[serde(default)]
        bytes: u64,
    }
    let a: A = serde_json::from_str(json).map_err(|e| format!("db get: {e}"))?;
    // A string as announced; a JSON value as itself, pretty.
    let value = match a.value {
        Value::String(s) => s,
        other => serde_json::to_string_pretty(&other).unwrap_or_default(),
    };
    Ok(DbValue {
        value,
        masked: a.masked,
        bytes: a.bytes,
    })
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

/// Whether typed text at an S3 folder is a wildcard (3.31.1): it holds
/// `*` or `?`.
pub fn is_glob(q: &str) -> bool {
    q.contains(['*', '?'])
}

/// Whether more keys may follow a plain S3 listing (3.32.0): Kludge's
/// stderr note says it listed one page (`cloud s3 ls: one page of
/// s3://… (--all lists every page)`, printed exactly when S3 has a next
/// page), or, from a Kludge that says nothing, the page is S3's whole
/// page (`S3_PAGE` entries).
pub fn s3_more(stderr: &str, entries: usize) -> bool {
    stderr
        .lines()
        .any(|l| l.contains("one page of s3://") && l.contains("--all"))
        || entries == super::S3_PAGE
}

/// The text a wildcard starts with (3.32.0: `report-2026*` gives
/// `report-2026`), which S3 can list by: None when it starts with `*` or
/// `?`, or holds a `/` before its first wildcard (a name never does).
pub fn glob_literal(q: &str) -> Option<&str> {
    let at = q.find(['*', '?'])?;
    let lit = &q[..at];
    (!lit.is_empty() && !lit.contains('/')).then_some(lit)
}

/// A wildcard over a name in an S3 folder (3.31.1: "can it have wildcard
/// search within a folder?", the user): `*` any run of characters, `?`
/// one, neither across a `/`; case-insensitive and anchored at both ends
/// (`*.json` is the names ending in `.json`).
pub fn glob(pattern: &str, name: &str) -> bool {
    // 3.32.0: two cursors and the last `*` to go back to (no table per
    // pattern character): a folder of 70,000 names is matched in a few
    // ms. A `*` never takes a `/`, so once it would, nothing matches.
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let s: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < s.len() {
        match p.get(i) {
            Some('*') => {
                star = Some((i, j));
                i += 1;
            }
            Some('?') if s[j] != '/' => {
                i += 1;
                j += 1;
            }
            Some(&c) if c != '?' && c == s[j] => {
                i += 1;
                j += 1;
            }
            _ => match star {
                Some((si, sj)) if s[sj] != '/' => {
                    star = Some((si, sj + 1));
                    i = si + 1;
                    j = sj + 1;
                }
                _ => return false,
            },
        }
    }
    p[i..].iter().all(|&c| c == '*')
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

/// `kludge --version` → (major, minor, patch): the first word that
/// starts with a digit (7.1.0 prints a banner before it).
pub fn version(text: &str) -> Option<(u32, u32, u32)> {
    let word = strip_ansi(text)
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))?
        .to_string();
    let mut it = word
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty());
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next().and_then(|s| s.parse().ok()).unwrap_or(0),
    ))
}

/// `kg show <target> --json` (Kludge 5.16.0): one symbol's indexed
/// lines, where they start, and the notes linking it (with `--notes`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct KgShown {
    pub repo: String,
    pub path: String,
    pub start: u32,
    #[serde(default)]
    pub qualname: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub notes: Vec<KgShowNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct KgShowNote {
    pub title: String,
    #[serde(default)]
    pub line: u32,
    /// It links the file, not the symbol.
    #[serde(default)]
    pub file: bool,
}

pub fn kg_show(json: &str) -> Result<KgShown, String> {
    serde_json::from_str(json).map_err(|e| format!("kg show: {e}"))
}

impl KgShown {
    /// The detail's pieces: the lines, then the notes linking it as
    /// `kg show --notes` prints them (its header dim), then what Kludge
    /// said on stderr, dim (`the file has changed since it was indexed`).
    pub fn spans(&self, stderr: &str) -> Vec<crate::sources::Span> {
        use crate::sources::Span;
        let mut out = Vec::new();
        if !self.source.is_empty() {
            let nl = if self.source.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            out.push(Span::plain(format!("{}{nl}", self.source)));
        }
        if !self.notes.is_empty() {
            let target = format!("{}:{}#{}", repo_name(&self.repo), self.path, self.qualname);
            out.push(Span::dim(format!("\n-- notes linking {target}:\n")));
            for n in &self.notes {
                let what = if n.file { ", the file" } else { "" };
                out.push(Span::plain(format!(
                    "  {}  (line {}{what})\n",
                    n.title, n.line
                )));
            }
        }
        let err = strip_ansi(stderr);
        let err = err.trim();
        if !err.is_empty() {
            out.push(Span::dim(format!("\n{err}\n")));
        }
        out
    }

    /// How many of `spans`' lines are code.
    pub fn code_lines(&self) -> usize {
        self.source.lines().count()
    }
}

/// The arguments of a `Run` verb (`kg show <arg>`, …).
pub fn run_args(verb: RunVerb, arg: &str) -> Vec<String> {
    vec!["kg".into(), verb.word().into(), arg.to_string()]
}

/// A curl command in clipboard text: `curl ` after trimming, a shell
/// prompt (`$ `) allowed in front. The command without the prompt.
pub fn curl_command(text: &str) -> Option<&str> {
    let t = text.trim();
    let t = t.strip_prefix('$').map_or(t, str::trim_start);
    let rest = t.strip_prefix("curl")?;
    rest.starts_with([' ', '\t', '\\']).then_some(t)
}

/// What a curl command is shown as: its method and URL, the URL's query
/// cut (`?…`); never its headers or body, which can hold tokens.
pub fn curl_target(cmd: &str) -> String {
    let words: Vec<String> = cmd
        .split_whitespace()
        .map(|w| w.trim_matches(|c| c == '\'' || c == '"').to_string())
        .collect();
    let mut method = None;
    let mut data = false;
    let mut url = None;
    let mut i = 1;
    while i < words.len() {
        let w = words[i].as_str();
        match w {
            "-X" | "--request" => {
                method = words.get(i + 1).cloned();
                i += 1;
            }
            _ if w.starts_with("-X") && w.len() > 2 => method = Some(w[2..].to_string()),
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--json" | "-F" | "--form" => {
                data = true
            }
            _ if url.is_none() && (w.starts_with("http://") || w.starts_with("https://")) => {
                url = Some(w.to_string())
            }
            _ => {}
        }
        i += 1;
    }
    let method = method.unwrap_or_else(|| if data { "POST" } else { "GET" }.into());
    let url = url.map_or("(no URL)".to_string(), |u| match u.split_once('?') {
        Some((base, _)) => format!("{base}?…"),
        None => u,
    });
    format!("{} {url}", method.to_uppercase())
}

/// The line an import ends with on stderr (`imported curl (curl): 1
/// request(s), 0 folder(s)`; a linked Bruno folder imported again:
/// `refreshed Fake Bruno: +0 ~0 -0`), for the footer.
pub fn imported_line(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .find(|l| l.starts_with("imported ") || l.starts_with("refreshed "))
}

// ───────── 3.11.0: the Import curl form ─────────

/// One header or query parameter of a dry run; `masked`: `value` is
/// Kludge's mask, drawn hidden.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pair {
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub masked: bool,
}

/// A dry run's body: `kind` `json`, `form`, `text` or `none`, and at
/// most 200 characters of it (secret JSON fields masked by Kludge).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct BodyPreview {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub preview: String,
}

/// `http import --curl - --dry-run --json` (Kludge 6.4.0; `url` without
/// its query, which is `query`):
/// what the import would add, nothing written. `name` is the name
/// Kludge would give it; `auth` `bearer`, `basic` or null.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CurlPreview {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub name: String,
    /// A request's headers; with `kind: "entry"` (Kludge 8.1.0) the
    /// names the flow would carry (each a `Pair` with no value).
    #[serde(default, deserialize_with = "pairs_or_names")]
    pub headers: Vec<Pair>,
    #[serde(default)]
    pub query: Vec<Pair>,
    #[serde(default)]
    pub body: Option<BodyPreview>,
    #[serde(default)]
    pub auth: Option<String>,
    /// 3.26.0 (Kludge 8.1.0, `--collection` given): `entry` when the
    /// curl matches a request of the collection (it becomes a flow on
    /// it), `request` when it does not; None before 8.1.0.
    #[serde(default)]
    pub kind: Option<String>,
    /// The request it matched (`http ls` path).
    #[serde(default)]
    pub matched: Option<String>,
    /// The flow's name: the first value captured (None: nothing was).
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    /// The headers left out of the flow (Authorization, Cookie, Host,
    /// Content-Length, and those the request has already).
    #[serde(default)]
    pub dropped: Vec<String>,
    /// 3.31.2 (Kludge 8.5.0): with `kind: "request"`, the request the
    /// curl nearly matched and why it did not; None with a match, with
    /// nothing close, or before 8.5.0.
    #[serde(default)]
    pub near: Option<Near>,
}

/// `near` of an import dry run (Kludge 8.5.0): the closest request's
/// `http ls` path and why the curl is not a flow of it (`segment 3:
/// runFlwo is not runFlow`, `host dev.test is not localhost:8002`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Near {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub why: String,
}

impl CurlPreview {
    /// The curl matched a request: a flow on it (Kludge 8.1.0).
    pub fn is_flow(&self) -> bool {
        self.kind.as_deref() == Some("entry")
    }
}

/// `headers` as a dry run gives them: `[{key, value, masked}]`, or (a
/// flow's, Kludge 8.1.0) `["Name"]`.
fn pairs_or_names<'de, D>(d: D) -> Result<Vec<Pair>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum One {
        Pair(Pair),
        Name(String),
    }
    let v: Option<Vec<One>> = Option::deserialize(d)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|o| match o {
            One::Pair(p) => p,
            One::Name(key) => Pair {
                key,
                value: String::new(),
                masked: false,
            },
        })
        .collect())
}

pub fn curl_preview(json: &str) -> Result<CurlPreview, String> {
    serde_json::from_str(json).map_err(|e| format!("http import --dry-run: {e}"))
}

/// A real import's `--json` answer: where the request went. `path` is
/// as `http ls` prints it; the panel finds the row by it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Imported {
    pub collection: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub created_collection: bool,
    /// 3.26.0 (Kludge 8.1.0): `entry` when it became a flow `entry` on
    /// request `matched` (no request was added); `updated`: one of that
    /// name was replaced.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub matched: Option<String>,
    #[serde(default)]
    pub updated: bool,
}

impl Imported {
    /// It became a flow on a request (Kludge 8.1.0).
    pub fn is_flow(&self) -> bool {
        self.kind.as_deref() == Some("entry")
    }

    /// `added flow <name> to <request>`: the request as its collection
    /// names it (`flows/executeFlow` is `executeFlow`).
    pub fn flow_line(&self) -> String {
        let name = self.entry.as_deref().unwrap_or("");
        let matched = self.matched.as_deref().unwrap_or("");
        let short = matched
            .strip_prefix(&format!("{}/", self.collection))
            .unwrap_or(matched);
        if self.updated {
            format!("replaced flow {name} on {short}")
        } else {
            format!("added flow {name} to {short}")
        }
    }
}

pub fn imported(json: &str) -> Result<Imported, String> {
    serde_json::from_str(json).map_err(|e| format!("http import: {e}"))
}

/// An older Kludge's `http import --curl -` (6.3.1): the request's name
/// and collection from `request `POST /v1/orders (2)` added to the curl
/// collection`, and its `http ls` path. None when the line is not there.
pub fn added_request(stderr: &str) -> Option<Imported> {
    let clean = strip_ansi(stderr);
    let line = clean
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("request `") && l.contains("` added to the "))?;
    let rest = line.strip_prefix("request `")?;
    let (name, after) = rest.rsplit_once("` added to the ")?;
    let collection = after.strip_suffix(" collection")?;
    Some(Imported {
        collection: collection.to_string(),
        folder: None,
        name: name.to_string(),
        path: format!("{collection}/{name}"),
        created_collection: false,
        kind: None,
        entry: None,
        matched: None,
        updated: false,
    })
}

/// `http import`'s flags are those of an older Kludge: 6.3.1 says
/// `unknown flag` to `--help` and `--curl takes one argument` to
/// `--curl - --dry-run` (which `needs_newer` does not know).
pub fn old_import(stderr: &str) -> bool {
    needs_newer(stderr) || strip_ansi(stderr).contains("--curl takes one argument")
}

/// What `http import --help` says this Kludge takes: (`--collection`,
/// `--replace`). Kludge prints its help on stderr, so both are looked at.
pub fn import_flags(help: &str) -> (bool, bool) {
    (help.contains("--collection"), help.contains("--replace"))
}

/// The form field a refused import is about, by Kludge's words: the
/// request name (taken), the folder, the collection, else the command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum About {
    Curl,
    Collection,
    Folder,
    Name,
    /// The flow's name (3.26.0).
    Flow,
    /// Nothing in particular (a protocol mismatch, a timeout).
    Form,
}

pub fn refusal_about(msg: &str) -> About {
    // Kludge 6.4.0 names the flag first: `http import: --collection
    // `a/b`: a collection name has no /`, `--folder `a//b`: an empty
    // folder name`, `--name: a name, not empty`, `--curl: the command
    // starts with `curl``; a taken name is `request `x` already exists in
    // shop/orders (--replace overwrites it)`.
    let first = msg.lines().next().unwrap_or("").trim();
    let t = first.strip_prefix("http import: ").unwrap_or(first);
    if t.starts_with("--collection") {
        About::Collection
    } else if t.starts_with("--folder") {
        About::Folder
    } else if t.starts_with("--entry") || entry_taken(t) {
        About::Flow
    } else if t.starts_with("--name") || name_taken(t) {
        About::Name
    } else if t.starts_with("--curl") {
        About::Curl
    } else {
        // A protocol mismatch, a timeout, anything else: under the form.
        About::Form
    }
}

/// A name already taken (exit 1, nothing written): `--replace` would
/// overwrite it.
pub fn name_taken(msg: &str) -> bool {
    msg.contains("already exists in") && msg.contains("--replace")
}

/// A flow's name already taken in the collection (Kludge 8.1.0, exit 1:
/// ``entry `x` exists in <c> (--replace overwrites)``): `--replace`
/// would overwrite it.
pub fn entry_taken(msg: &str) -> bool {
    msg.contains("entry `") && msg.contains(" exists in ") && msg.contains("--replace")
}

/// The line `http run` ends with (`run Fake: 1 passed, 1 failed | 5
/// ms`), for the footer.
pub fn run_line(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .rfind(|l| l.starts_with("run ") && l.contains(" passed"))
}

// One key of a profile (`profile show --json`, Kludge 5.19.0) is a
// `sources::env::EnvEntry`: `part` is `http` or `env`.

/// `profile show <name> --all --json`: `[{key, masked, part, secret,
/// value}]`, http first, in the profile's order.
pub fn env_entries(json: &str) -> Result<Vec<EnvEntry>, String> {
    let mut v: Vec<EnvEntry> =
        serde_json::from_str(json).map_err(|e| format!("profile show: {e}"))?;
    for e in &mut v {
        e.hide = e.masked || e.secret;
    }
    Ok(v)
}

/// `profile set … --json`: `{profile, part, key, secret, created}` (the
/// value is never in it). The footer line.
pub fn set_answer(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct A {
        key: String,
        #[serde(default)]
        secret: bool,
        #[serde(default)]
        created: bool,
    }
    let a: A = serde_json::from_str(json).map_err(|e| format!("profile set: {e}"))?;
    let what = if a.created { "added" } else { "saved" };
    let secret = if a.secret { " (secret)" } else { "" };
    Ok(format!("{what} {}{secret}", a.key))
}

/// `profile unset … --json`: `{profile, removed: [{part, key}]}`. The
/// footer line.
pub fn unset_answer(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Gone {
        key: String,
    }
    #[derive(Deserialize)]
    struct A {
        #[serde(default)]
        removed: Vec<Gone>,
    }
    let a: A = serde_json::from_str(json).map_err(|e| format!("profile unset: {e}"))?;
    let keys: Vec<String> = a.removed.into_iter().map(|g| g.key).collect();
    Ok(if keys.is_empty() {
        "nothing removed".into()
    } else {
        format!("deleted {}", keys.join(", "))
    })
}

#[cfg(test)]
mod tests {
    use super::super::BuiltKids;
    use super::*;

    const HTTP_LS: &str = include_str!("../testdata/kludge-http-ls.json");
    const HTTP_LS_63: &str = include_str!("../testdata/kludge-http-ls-6.3.json");
    const HTTP_LS_FIELDS: &str = include_str!("../testdata/kludge-http-ls-fields.json");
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

    /// The tree of a listing, as `name [kids]` lines.
    fn outline(b: &[Built], depth: usize, out: &mut Vec<String>) {
        for x in b {
            out.push(format!("{}{}", "  ".repeat(depth), x.text));
            outline(kids(x), depth + 1, out);
        }
    }

    /// 3.11.0: a request name with `/` in it (`POST /v1/orders`, what an
    /// import of `curl -X POST …/v1/orders` is called) is a name, not
    /// folders `POST ` › `v1` (Kludge 6.3.1's `http ls`, measured on a
    /// scratch store).
    #[test]
    fn a_request_name_with_a_slash_stays_one_name() {
        let t = http_tree(HTTP_LS_63).unwrap();
        let mut o = Vec::new();
        outline(&t, 0, &mut o);
        assert_eq!(
            o,
            [
                "curl",
                "  POST /v1/orders",
                "  POST /v1/orders (2)",
                "Fake Orders",
                "  v1",
                "    admin",
                // Without Kludge's fields nothing tells this `/` from a
                // folder's: only a name that starts with its method (or
                // with `/`) is known to be one.
                "      reset a",
                "        POST b",
                "    GET /v1/orders",
                "  GET ping",
            ]
        );
    }

    /// The newer listing's `collection` / `folder` / `name` (Kludge 6.4.0
    /// on a scratch store, fake values): the tree follows them, `path` is
    /// kept whole for `http show` / `send`, a folder's path is what `http
    /// run` takes.
    #[test]
    fn a_newer_listing_is_keyed_on_its_fields_never_a_split_path() {
        let t = http_tree(HTTP_LS_FIELDS).unwrap();
        let mut o = Vec::new();
        outline(&t, 0, &mut o);
        assert_eq!(
            o,
            [
                "shop",
                "  orders",
                "    new",
                "      POST /v1/items",
                "      POST second",
                "  POST GET a/b",
                "  POST /v1/login",
                "  POST /v1/login (2)",
            ]
        );
        let new = &kids(&kids(&t[0])[0])[0];
        assert_eq!(
            new.item,
            Item::Folder {
                path: "shop/orders/new".into()
            }
        );
        assert_eq!(
            kids(&t[0])[1].item,
            Item::Request {
                path: "shop/GET a/b".into()
            }
        );
        assert_eq!(request_text("GET", "get orders"), "GET get orders");
        assert_eq!(request_text("GET", "GETTER"), "GET GETTER");
        assert_eq!(request_text("POST", "POST /x"), "POST /x");
    }

    /// The form's answers: 6.3.1's and 6.4.0's, measured on a scratch
    /// store (fake values).
    #[test]
    fn import_answers_old_and_new() {
        let again = include_str!("../testdata/kludge-http-import-curl-again.txt");
        let a = added_request(again).unwrap();
        assert_eq!(
            (a.collection.as_str(), a.name.as_str(), a.path.as_str()),
            ("curl", "POST /v1/orders (3)", "curl/POST /v1/orders (3)")
        );
        assert!(added_request("imported curl (curl): 1 request(s)").is_none());
        let i = imported(include_str!("../testdata/kludge-import-curl.json")).unwrap();
        assert_eq!(i.path, "shop/orders/new/POST /v1/items");
        assert_eq!(i.folder.as_deref(), Some("orders/new"));
        assert!(i.created_collection);
        let p = curl_preview(include_str!("../testdata/kludge-import-dry-run.json")).unwrap();
        assert_eq!(p.auth.as_deref(), Some("bearer"));
        assert_eq!(p.url, "https://h.test/v1/login", "the query is in `query`");
        assert_eq!(p.name, "POST /v1/login");
        let q: Vec<(&str, bool)> = p.query.iter().map(|x| (x.key.as_str(), x.masked)).collect();
        assert_eq!(q, [("page", false), ("api_key", true)]);
        assert_eq!(p.body.map(|b| b.kind), Some("json".into()));
        // 6.3.1 to the new flags: an older import, also where
        // `needs_newer` does not know the words.
        let help = include_str!("../testdata/kludge-old-import-help.txt");
        let dry = include_str!("../testdata/kludge-old-import-dry-run.txt");
        assert!(old_import(help) && old_import(dry));
        assert!(!needs_newer(dry));
        assert_eq!(
            import_flags(include_str!("../testdata/kludge-import-help.txt")),
            (true, true)
        );
        assert_eq!(
            import_flags("usage: kludge http import <path>"),
            (false, false)
        );
        // A refusal goes under the field Kludge 6.4.0 names (measured on
        // a scratch store); a usage error's usage text is left out.
        let field = |f: &str| refusal_about(&error_text(f));
        let taken = error_text(include_str!("../testdata/kludge-import-taken.txt"));
        assert_eq!(
            taken,
            "http import: request `POST /v1/items` already exists in shop/orders/new (--replace overwrites it)"
        );
        assert_eq!(refusal_about(&taken), About::Name);
        assert!(name_taken(&taken));
        let slash = error_text(include_str!(
            "../testdata/kludge-import-slash-collection.txt"
        ));
        assert_eq!(
            slash,
            "http import: --collection `a/b`: a collection name has no /"
        );
        assert_eq!(refusal_about(&slash), About::Collection);
        assert!(!name_taken(&slash));
        assert_eq!(
            field(include_str!("../testdata/kludge-import-empty-folder.txt")),
            About::Folder
        );
        assert_eq!(
            field(include_str!("../testdata/kludge-import-not-curl.txt")),
            About::Curl
        );
        assert_eq!(
            field(include_str!("../testdata/kludge-import-empty-name.txt")),
            About::Name
        );
        assert_eq!(
            refusal_about("kludge server speaks protocol 18, this client 17"),
            About::Form
        );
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

    /// 3.31.1: an S3 folder's wildcard.
    #[test]
    fn a_wildcard_is_anchored_case_insensitive_and_stays_in_its_folder() {
        assert!(is_glob("*.json") && is_glob("a?c") && !is_glob("report"));
        // `*.json`: names ending in `.json`, any case.
        assert!(glob("*.json", "app.json") && glob("*.json", "Report-2026.JSON"));
        assert!(!glob("*.json", "app.json.bak") && !glob("*.json", "notes.txt"));
        // Anchored at the start too.
        assert!(glob("report-2026*", "report-2026-01.csv"));
        assert!(!glob("report-2026*", "old-report-2026.csv"));
        // `?`: one character.
        assert!(glob("a?c", "abc") && glob("a?c", "ABC"));
        assert!(!glob("a?c", "abbc") && !glob("a?c", "ac"));
        // 3.32.0 (backtracking, no table): `*` never takes a `/`, `?`
        // neither; several stars; a star at the end takes the rest.
        assert!(!glob("a*c", "ab/c") && !glob("a?c", "a/c") && glob("a/c", "a/c"));
        assert!(glob("*a*b*", "xxaxxbxx") && !glob("*a*b*", "xxbxxaxx"));
        assert!(glob("a*", "a") && glob("*", "") && !glob("?", ""));
        assert!(glob("*.json", "a.json.json") && glob("*aab", "aaaab"));
        // Neither crosses a `/`.
        assert!(!glob("a*c", "a/c") && !glob("a?c", "a/c") && !glob("*", "x/y"));
        assert!(glob("*/", "2026/") && glob("*", ""));
        assert!(glob("a**c", "abxc") && glob("*", "anything"));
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

    const PRESETS: &str = include_str!("../testdata/kludge-http-presets.json");
    const TOKEN_PRESET: &str = include_str!("../testdata/kludge-http-token-preset.json");
    const LOGIN: &str = include_str!("../testdata/kludge-cloud-login.json");
    const LOGIN_STATIC: &str = include_str!("../testdata/kludge-cloud-login-static.json");
    const LOGIN_VAULT: &str = include_str!("../testdata/kludge-cloud-login-vault.json");
    const SEND_I: &str = include_str!("../testdata/kludge-http-send-i.txt");
    const OLD_PRESETS: &str = include_str!("../testdata/kludge-old-http-presets.txt");
    const OLD_LOGIN: &str = include_str!("../testdata/kludge-old-cloud-login.txt");
    const OLD_TOKEN: &str = include_str!("../testdata/kludge-old-token-preset.txt");

    #[test]
    fn tokens_are_read_but_never_kept_in_a_hint() {
        let (tok, info) = token(TOKEN_PRESET).unwrap();
        assert_eq!(tok, "fake-preset-token-0000-wxyz");
        assert_eq!(info.source, "fetched");
        let hint = expiry_words(info.expires_at, 1000 - 54 * 60 + 10, "none");
        assert_eq!(hint, "expires in 54m");
        assert_eq!(expiry_words(info.expires_at, 2000, "none"), "expired");
        assert_eq!(expiry_words(0, 5, "no expiry known"), "no expiry known");
        assert_eq!(expiry_words(1000 + 7500, 1000, "x"), "expires in 2h 5m");
        assert_eq!(curl(r#"{"command":"curl x"}"#).unwrap(), "curl x");
    }

    #[test]
    fn presets_list_name_expiry_grant_and_host() {
        let p = presets(PRESETS).unwrap();
        assert_eq!(
            p.iter().map(|x| x.prefix.as_str()).collect::<Vec<_>>(),
            ["OKTA", "AUTH0_DEV"]
        );
        let now = 1000 - 54 * 60 + 10;
        assert_eq!(
            preset_hint(&p[0], None, now),
            "expires in 54m · client_credentials · example.okta.test"
        );
        assert_eq!(
            preset_hint(&p[1], None, now),
            "no token cached · password · dev.auth0.test"
        );
        // A fetch in this open knows the new expiry.
        let fetched = TokenInfo {
            source: "fetched".into(),
            expires_at: now + 3600,
        };
        assert!(preset_hint(&p[1], Some(&fetched), now).starts_with("expires in 1h 0m"));
        // Missing fields and a null expiry are tolerated.
        let p = presets(r#"[{"prefix":"X","expires_at":null}]"#).unwrap();
        assert_eq!(preset_hint(&p[0], None, now), "no token cached");
        assert!(presets("{}").is_err());
    }

    #[test]
    fn login_says_who_how_and_until_when() {
        let now = 1000 - 54 * 60 + 10;
        assert_eq!(
            login_lines(&login(LOGIN).unwrap(), now),
            ["logged in: dev · stored · expires in 54m"]
        );
        assert_eq!(
            login_lines(&login(LOGIN_STATIC).unwrap(), now),
            ["logged in: local · static keys"]
        );
        assert_eq!(
            login_lines(&login(LOGIN_VAULT).unwrap(), now),
            [
                "logged in: qa · login · expires in 54m",
                "vault: ok · lease 3600 s"
            ]
        );
        assert!(login("not json").is_err());
    }

    #[test]
    fn an_older_kludge_is_told_from_an_ordinary_error() {
        for old in [OLD_PRESETS, OLD_LOGIN, OLD_TOKEN] {
            assert!(needs_newer(old), "{}", &old[..60]);
        }
        assert!(!needs_newer(NO_CREDS));
        assert!(!needs_newer(
            "http token: unknown preset prefix `NOPE`; the profile has OKTA, AUTH0_DEV"
        ));
        assert!(!needs_newer(""));
    }

    #[test]
    fn secret_header_and_json_values_are_found() {
        let found: Vec<(&str, &str)> = SEND_I
            .lines()
            .filter_map(|l| secret_span(l).map(|r| (l.split(':').next().unwrap(), &l[r])))
            .collect();
        assert_eq!(
            found,
            [
                ("set-cookie", "sid=fake-cookie-value-5678; Path=/"),
                ("x-api-key", "fake-api-key-abcd"),
                ("{\"status\"", "fake-not-a-real-token-1234"),
            ]
        );
        assert_eq!(
            secret_span("Authorization: Bearer abc.def")
                .map(|r| &"Authorization: Bearer abc.def"[r]),
            Some("Bearer abc.def")
        );
        assert_eq!(secret_span("content-type: application/json"), None);
        assert_eq!(secret_span("HTTP 200 OK  12 ms  64 B"), None);
        assert_eq!(
            secret_span(r#"  "key": "app/readme.txt","#),
            None,
            "key alone is not a JSON secret"
        );
        let l = r#"  "client_secret": "a\"b", "n": 1"#;
        assert_eq!(secret_span(l).map(|r| &l[r]), Some(r#"a\"b"#));
        assert_eq!(secret_span(r#""password": """#), None);
    }

    const IMPORT: &str = include_str!("../testdata/kludge-http-import.txt");
    const IMPORT_CURL: &str = include_str!("../testdata/kludge-http-import-curl.txt");
    const IMPORT_CURL_BAD: &str = include_str!("../testdata/kludge-http-import-curl-bad.txt");
    const HTTP_RUN: &str = include_str!("../testdata/kludge-http-run.txt");
    const OLD_PROFILE: &str = include_str!("../testdata/kludge-old-profile.txt");
    const PROFILE_SHOW: &str = include_str!("../testdata/kludge-profile-show.json");
    const PROFILE_SHOW_REVEAL: &str = include_str!("../testdata/kludge-profile-show-reveal.json");
    const PROFILE_SET: &str = include_str!("../testdata/kludge-profile-set.json");
    const PROFILE_UNSET: &str = include_str!("../testdata/kludge-profile-unset.json");
    const UNSET_MISSING: &str = include_str!("../testdata/kludge-profile-unset-missing.txt");
    const UNKNOWN_VERB_519: &str = include_str!("../testdata/kludge-unknown-verb-5.19.txt");
    // Kludge 6.2.0 on a scratch store (fake values only), and 6.0.1.
    const DB_LIST_62: &str = include_str!("../testdata/kludge-db-list-6.2.txt");
    const DB_ROWS: &str = include_str!("../testdata/kludge-db-rows.json");
    const DB_ROWS_AFTER: &str = include_str!("../testdata/kludge-db-rows-after.json");
    const DB_ROWS_LAST: &str = include_str!("../testdata/kludge-db-rows-last.json");
    const DB_ROWS_HISTORY: &str = include_str!("../testdata/kludge-db-rows-history.json");
    const DB_GET: &str = include_str!("../testdata/kludge-db-get.json");
    const DB_GET_REVEAL: &str = include_str!("../testdata/kludge-db-get-reveal.json");
    const DB_GET_HISTORY: &str = include_str!("../testdata/kludge-db-get-history.json");
    const DB_NO_ROW: &str = include_str!("../testdata/kludge-db-no-row.txt");
    const DB_NO_TABLE: &str = include_str!("../testdata/kludge-db-no-table.txt");
    const DB_FTS: &str = include_str!("../testdata/kludge-db-fts.txt");
    const DB_N0: &str = include_str!("../testdata/kludge-db-n0.txt");
    const UNKNOWN_VERB_62: &str = include_str!("../testdata/kludge-db-unknown-verb-6.2.txt");
    const OLD_DB_ROWS: &str = include_str!("../testdata/kludge-old-db-rows.txt");
    const OLD_DB_GET: &str = include_str!("../testdata/kludge-old-db-get.txt");

    #[test]
    fn db_rows_and_get_as_6_2_0_gives_them_and_what_6_0_1_says() {
        // 6.0.1: `db: unknown flag --json`, exit 1; 6.2.0, an unknown
        // `db` verb: `db: unknown or malformed subcommand`, exit 2.
        assert!(needs_newer(OLD_DB_ROWS));
        assert!(needs_newer(OLD_DB_GET));
        assert!(needs_newer(UNKNOWN_VERB_62));
        // Ordinary errors, said as Kludge says them.
        for (e, said) in [
            (DB_NO_ROW, "no row `nope` in `env/profiles`"),
            (DB_NO_TABLE, "no table `nope` (kludge db list names them)"),
            (DB_FTS, "fts_notes is a full-text index, not a table"),
        ] {
            assert!(!needs_newer(e), "{said}");
            assert_eq!(error_text(e), said);
        }
        assert!(
            !needs_newer(DB_N0),
            "-n 0 is a usage error, not an old Kludge"
        );
        // 6.2.0's `db list` reads as before.
        let t = db_tables(DB_LIST_62);
        assert_eq!(
            texts(&t),
            [
                "env/history",
                "env/meta",
                "env/profiles",
                "http/collections",
                "http/history",
                "http/history_body"
            ]
        );
        let (rows, next) = db_page(DB_ROWS, "env/profiles").unwrap();
        assert_eq!(texts(&rows), ["dev", "local"]);
        assert_eq!(next.as_deref(), Some("local"), "the last key shown");
        assert!(rows[0].hint.starts_with("489 B · {\"cookies\":[]"));
        let (rows, next) = db_page(DB_ROWS_AFTER, "env/profiles").unwrap();
        assert_eq!(texts(&rows), ["pluck-scratch", "prod"]);
        assert_eq!(
            rows[0].hint, "833 B · ••••••••",
            "a masked preview is hidden"
        );
        assert_eq!(
            rows[0].item,
            Item::DbRow {
                table: "env/profiles".into(),
                key: "pluck-scratch".into(),
                masked: true
            }
        );
        assert_eq!(next.as_deref(), Some("prod"));
        assert_eq!(db_page(DB_ROWS_LAST, "env/profiles").unwrap().1, None);
        assert!(db_page("[]", "t").is_err());
        // Binary keys: as Kludge gives them; a time key's hint is its time.
        let (rows, _) = db_page(DB_ROWS_HISTORY, "http/history").unwrap();
        assert_eq!(rows[0].text, "hex:00065f6bb26479e1");
        assert_eq!(rows[0].hint, "2026-11-04 04:20:19 UTC · 1.3 KiB · ••••••••");
        assert_eq!(
            time_key("hex:00065f6bb26479e1").as_deref(),
            Some("2026-11-04 04:20:19 UTC")
        );
        assert_eq!(time_key("hex:0001"), None, "not 8 bytes");
        assert_eq!(
            time_key("hex:ffffffffffffffff"),
            None,
            "not a plausible time"
        );
        assert_eq!(time_key("dev"), None);
        assert_eq!(utc_words(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc_words(951_782_400), "2000-02-29 00:00:00 UTC");
        // Kludge matches binary keys by whole bytes.
        assert_eq!(db_prefix("hex:00065f6bb264b"), "hex:00065f6bb264");
        assert_eq!(db_prefix("hex:0"), "hex:");
        assert_eq!(db_prefix("hex:00"), "hex:00");
        assert_eq!(db_prefix("hex:0z1"), "hex:0z1");
        assert_eq!(db_prefix("dev"), "dev");
        // Values: masked holds Kludge's mask, never the fake secrets.
        let v = db_value(DB_GET).unwrap();
        assert!(v.masked && v.value.contains("********") && v.bytes == 833);
        for fake in ["fake-api-token-1234", "fake-db-password-5678"] {
            assert!(!v.value.contains(fake), "{fake}");
        }
        let v = db_value(DB_GET_REVEAL).unwrap();
        assert!(!v.masked && v.value.contains("fake-api-token-1234"));
        assert!(!v.value.contains("********"));
        // An HTTP header's value (`{key, value}`) is masked in a history row.
        let v = db_value(DB_GET_HISTORY).unwrap();
        assert!(v.masked && !v.value.contains("fake-bearer-9999"));
        // A value given as JSON, not a string: pretty, as itself.
        let v = db_value(r#"{"table":"t","key":"k","value":{"a":1},"masked":false,"bytes":7}"#)
            .unwrap();
        assert_eq!(v.value, "{\n  \"a\": 1\n}");
        assert_eq!(
            db_rows_args("t", "", None),
            ["db", "rows", "t", "-n", "200", "--json"]
        );
        assert_eq!(
            db_rows_args("t", "ab", Some("k")),
            [
                "db", "rows", "t", "--prefix", "ab", "-n", "200", "--after", "k", "--json"
            ]
        );
        assert_eq!(
            db_get_args("http/history", "hex:00065f6bb26479e1", true),
            [
                "db",
                "get",
                "http/history",
                "hex:00065f6bb26479e1",
                "--reveal",
                "--json"
            ]
        );
        // A full-text index is never a table, wherever its line is.
        let t = db_tables(
            "TABLE ROWS SIZE\nfts_notes 3 1.3 KiB\nnotes/items 3 10.7 KiB\ntotal (1 tables) 3 10.7 KiB\n",
        );
        assert_eq!(texts(&t), ["notes/items"]);
        assert!(matches!(t[0].kids, BuiltKids::Query));
    }

    #[test]
    fn curl_commands_are_told_from_other_text_and_shown_without_headers() {
        assert_eq!(curl_command("  curl http://x\n"), Some("curl http://x"));
        assert_eq!(curl_command("$ curl -s http://x"), Some("curl -s http://x"));
        assert_eq!(curl_command("$curl http://x"), Some("curl http://x"));
        assert_eq!(
            curl_command("curl \\\n  http://x"),
            Some("curl \\\n  http://x")
        );
        assert_eq!(curl_command("curly braces"), None);
        assert_eq!(curl_command("curl"), None);
        assert_eq!(curl_command("echo curl http://x"), None);
        let c = "curl -X post 'https://api.test/v1/items?api_key=fake-key-1234' \
                 -H 'Authorization: Bearer fake-token-5678' -d '{}'";
        assert_eq!(curl_target(c), "POST https://api.test/v1/items?…");
        assert!(!curl_target(c).contains("fake"));
        assert_eq!(
            curl_target("curl -d a=1 http://127.0.0.1:8080/ping"),
            "POST http://127.0.0.1:8080/ping"
        );
        assert_eq!(curl_target("curl -XPUT http://h/x"), "PUT http://h/x");
        assert_eq!(curl_target("curl localhost"), "GET (no URL)");
    }

    #[test]
    fn import_and_run_end_with_a_line_for_the_footer() {
        assert_eq!(
            imported_line(IMPORT),
            Some("imported Fake Postman (2) (Postman v2.1): 2 request(s), 1 folder(s)")
        );
        assert_eq!(
            imported_line(IMPORT_CURL),
            Some("imported curl (curl): 1 request(s), 0 folder(s)")
        );
        assert_eq!(imported_line(IMPORT_CURL_BAD), None);
        // Kludge 5.19.0, a linked Bruno folder imported again.
        assert_eq!(
            imported_line("refreshed Fake Bruno: +0 ~0 -0\n"),
            Some("refreshed Fake Bruno: +0 ~0 -0")
        );
        assert_eq!(
            error_text(IMPORT_CURL_BAD),
            "http import --curl: the command starts with `curl`"
        );
        assert_eq!(
            run_line(HTTP_RUN),
            Some("run Fake Postman: 1 passed, 1 failed | 4 ms")
        );
        assert_eq!(run_line("PASS  GET  ping  200  0 ms"), None);
    }

    #[test]
    fn profile_verbs_old_and_new() {
        // An unknown verb: exit 1 on 5.18.0, exit 2 on 5.19.0, the same words.
        assert!(needs_newer(OLD_PROFILE), "5.18.0 knows no profile show");
        assert!(needs_newer(UNKNOWN_VERB_519), "5.19.0's unknown verb");
        assert!(
            !needs_newer(UNSET_MISSING),
            "a missing key is an ordinary error"
        );
        assert_eq!(
            error_text(UNSET_MISSING),
            "profile unset: `NOPE` is not in the env part of profile `pluck-scratch`"
        );
        let masked = env_entries(PROFILE_SHOW).unwrap();
        let keys: Vec<(&str, &str, bool, bool, bool)> = masked
            .iter()
            .map(|e| (e.part.as_str(), e.key.as_str(), e.secret, e.masked, e.hide))
            .collect();
        assert_eq!(
            keys,
            [
                ("http", "baseUrl", false, false, false),
                ("http", "API_TOKEN", true, true, true),
                ("env", "AWS_REGION", false, false, false),
                // Plain, but its name looks secret: masked all the same.
                ("env", "MY_SECRET_THING", false, true, true),
                ("env", "DB_PASSWORD", true, true, true),
            ]
        );
        assert!(
            masked
                .iter()
                .filter(|e| e.masked)
                .all(|e| e.value == "********")
        );
        let real = env_entries(PROFILE_SHOW_REVEAL).unwrap();
        assert_eq!(real[1].value, "fake-api-token-0000-abcd");
        assert!(real.iter().all(|e| !e.masked));
        assert!(!real[3].hide, "a --reveal answer alone does not know");
        assert_eq!(set_answer(PROFILE_SET).unwrap(), "added NEW_KEY (secret)");
        assert_eq!(
            set_answer(r#"{"profile":"p","part":"env","key":"K","secret":false,"created":false}"#)
                .unwrap(),
            "saved K"
        );
        assert_eq!(
            unset_answer(PROFILE_UNSET).unwrap(),
            "deleted MY_SECRET_THING"
        );
        assert!(env_entries("not json").is_err());
        use crate::sources::env::valid_key;
        for good in ["A", "_x", "AWS_REGION_2", "baseUrl"] {
            assert!(valid_key(good), "{good}");
        }
        for bad in ["", "2A", "A-B", "A B", "é"] {
            assert!(!valid_key(bad), "{bad}");
        }
    }

    // ── 3.11.1: each parser against Kludge 6.6.0's real output (a
    // scratch store: fake notes, a scratch repo, one fake request) ──

    const R_HTTP_LS: &str = include_str!("../testdata/kludge-6.6-http-ls.json");
    const R_NOTES_LS: &str = include_str!("../testdata/kludge-6.6-notes-ls.json");
    const R_NOTES_SEARCH: &str = include_str!("../testdata/kludge-6.6-notes-search.json");
    const R_NOTES_RELATED: &str = include_str!("../testdata/kludge-6.6-notes-related.json");
    const R_KG_SEARCH: &str = include_str!("../testdata/kludge-6.6-kg-search.json");
    const R_KG_SYMBOL: &str = include_str!("../testdata/kludge-6.6-kg-symbol.json");
    const R_KG_ROOTS: &str = include_str!("../testdata/kludge-6.6-kg-roots.json");
    const R_KG_HUB: &str = include_str!("../testdata/kludge-6.6-kg-hub.json");
    const R_KG_DEPS: &str = include_str!("../testdata/kludge-6.6-kg-deps.json");
    const R_DB_LIST: &str = include_str!("../testdata/kludge-6.6-db-list.txt");
    const R_DB_ROWS: &str = include_str!("../testdata/kludge-6.6-db-rows.json");
    const R_DB_GET: &str = include_str!("../testdata/kludge-6.6-db-get.json");
    const R_PROFILES: &str = include_str!("../testdata/kludge-6.6-profile-list.txt");

    fn leaves(v: &[Built]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for b in v {
            match &b.kids {
                BuiltKids::Static(k) => out.extend(leaves(k)),
                _ => out.push((b.text.clone(), b.hint.clone())),
            }
        }
        out
    }

    #[test]
    fn http_ls_6_6_parses() {
        let t = http_tree(R_HTTP_LS).unwrap();
        assert_eq!(t[0].text, "Fake API");
        assert_eq!(
            leaves(&t),
            [(
                "GET ping".to_string(),
                "http://127.0.0.1:9/fake/ping".to_string()
            )]
        );
        let BuiltKids::Static(k) = &t[0].kids else {
            panic!()
        };
        assert_eq!(k[0].text, "health");
    }

    #[test]
    fn notes_ls_6_6_parses() {
        let t = notes_tree(R_NOTES_LS).unwrap();
        let l = leaves(&t);
        assert_eq!(l.len(), 4, "{l:?}");
        assert!(
            l.iter()
                .any(|(n, h)| n == "Fake note about fibonacci" && h.contains("scratch"))
        );
    }

    #[test]
    fn notes_search_6_6_parses() {
        let t = note_scored(R_NOTES_SEARCH).unwrap();
        assert_eq!(t[0].row.text, "Fake note about fibonacci");
        assert!(t[0].row.hint.contains("[fibonacci]"), "the snippet");
        assert_eq!(t[0].score, None);
    }

    #[test]
    fn notes_search_related_6_6_parses() {
        let t = note_scored(R_NOTES_RELATED).unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].row.text, "Fake note about fibonacci");
        assert!(t[0].score.is_some_and(|s| s > 0.7));
    }

    #[test]
    fn kg_search_6_6_parses() {
        let t = kg_scored(R_KG_SEARCH).unwrap();
        assert_eq!(t[0].row.text, "fibonacci");
        assert_eq!(t[0].kind, "function");
        assert!(
            t[0].row
                .hint
                .starts_with("function  repo/src/fib.py:1-6  0.7")
        );
        assert!(
            matches!(&t[0].row.item, Item::Hit { show: Some(s), line: 1, .. }
            if s == "repo:src/fib.py#fibonacci")
        );
    }

    #[test]
    fn kg_symbol_6_6_parses() {
        let t = kg_symbols_scored(R_KG_SYMBOL).unwrap();
        assert_eq!(t[0].row.text, "fibonacci");
        assert_eq!(t[0].row.hint, "function  repo/src/fib.py:1-6");
    }

    #[test]
    fn kg_roots_hub_and_deps_6_6_parse() {
        let roots = kg_roots(R_KG_ROOTS).unwrap();
        assert_eq!(roots.len(), 2);
        assert!(
            roots
                .iter()
                .all(|(r, indexed)| r.starts_with("/tmp/pluck-scratch/") && *indexed)
        );
        let hubs = kg_hubs(R_KG_HUB).unwrap();
        assert_eq!(hubs.len(), 2);
        assert!(hubs.iter().any(|h| h.text == "repo"), "{:?}", leaves(&hubs));
        assert!(kg_deps(R_KG_DEPS).unwrap().is_empty());
    }

    #[test]
    fn db_list_rows_and_get_6_6_parse() {
        let tables = db_tables(R_DB_LIST);
        assert_eq!(tables.len(), 12);
        assert!(tables.iter().any(|t| t.text == "notes/items"));
        let (rows, next) = db_page(R_DB_ROWS, "notes/items").unwrap();
        assert_eq!(rows.len(), 3);
        assert!(next.is_none());
        let v = db_value(R_DB_GET).unwrap();
        assert!(!v.masked);
        assert!(v.value.contains("Fibonacci is computed"));
    }

    #[test]
    fn profile_list_6_6_parses() {
        let (list, active) = profiles(R_PROFILES);
        assert_eq!(list.len(), 5);
        assert_eq!(active.as_deref(), Some("local"));
    }
    // 3.12.1: Kludge 6.8.0 on a scratch store (fake notes and code).
    const R68_DB_LIST: &str = include_str!("../testdata/kludge-6.8-db-list.txt");
    const R68_CHECK: &str = include_str!("../testdata/kludge-embeddings-check.json");
    const R68_CHECK_MISMATCH: &str =
        include_str!("../testdata/kludge-embeddings-check-mismatch.json");
    const R68_CHECK_FAILED: &str = include_str!("../testdata/kludge-embeddings-check-failed.json");
    const CHECK_ASSUMED: &str = include_str!("../testdata/kludge-embeddings-check-assumed.json");
    const R68_CHECK_TEXT: &str = include_str!("../testdata/kludge-embeddings-check.txt");
    const R68_CHECK_MISMATCH_TEXT: &str =
        include_str!("../testdata/kludge-embeddings-check-mismatch.txt");
    const R68_CHECK_FAILED_TEXT: &str =
        include_str!("../testdata/kludge-embeddings-check-failed.txt");
    const R68_STATUS: &str = include_str!("../testdata/kludge-server-status.txt");
    const R68_STATUS_QUEUED: &str = include_str!("../testdata/kludge-server-status-queued.txt");
    const R68_STATUS_REEMBEDDING: &str =
        include_str!("../testdata/kludge-server-status-reembedding.txt");
    const R68_STATUS_REEMBEDDED: &str =
        include_str!("../testdata/kludge-server-status-reembedded.txt");
    const R68_STATUS_OFF: &str = include_str!("../testdata/kludge-server-status-not-running.txt");
    const R68_FALLBACK: &str = include_str!("../testdata/kludge-vectors-unavailable.txt");

    #[test]
    fn db_list_6_8_keeps_a_vector_tables_dim_and_model_whole() {
        let t = db_tables(R68_DB_LIST);
        let names: Vec<&str> = t.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(
            names,
            [
                "coder/index/chunks",
                "coder/index/meta",
                "env/meta",
                "env/profiles",
                "kg/edges",
                "kg/meta",
                "kg/names",
                "kg/repos",
                "kg/symbols",
                "notes/items",
                "vec/meta"
            ]
        );
        assert_eq!(t[0].hint, "2 rows  16.7 KiB  (2048-dim, llama3.2:1b)");
        assert_eq!(t[3].hint, "5 rows  2.4 KiB  (config)");
        assert_eq!(t[9].hint, "403 rows  1.3 MiB  (768-dim, nomic-embed-text)");
        assert_eq!(t[10].hint, "2 rows  139 B");
        assert_eq!(
            t[0].item,
            Item::DbTable {
                name: "coder/index/chunks".into()
            }
        );
    }

    #[test]
    fn embeddings_check_json_6_8_reads_ok_mismatch_failed_and_an_older_table() {
        let ok = embed_check(R68_CHECK).unwrap();
        assert_eq!(ok.verdict, "ok");
        assert_eq!(ok.embedder_text(), "ollama nomic-embed-text (768-dim)");
        assert_eq!((ok.probe.ok, ok.probe.ms), (true, Some(35)));
        assert_eq!(ok.tables.len(), 2);
        assert!(ok.fix.is_none() && ok.mismatched().is_empty());
        assert_eq!(
            ok.summary(),
            "ok · ollama nomic-embed-text (768-dim) · 2 vector tables"
        );
        let m = embed_check(R68_CHECK_MISMATCH).unwrap();
        assert_eq!(m.mismatched(), ["coder/index/chunks", "notes/items"]);
        assert_eq!(
            m.summary(),
            "MISMATCH · ollama llama3.2:1b (2048-dim) · mismatched: coder/index/chunks, \
             notes/items"
        );
        assert!(
            m.fix
                .as_deref()
                .unwrap()
                .starts_with("start or restart the server")
        );
        let f = embed_check(R68_CHECK_FAILED).unwrap();
        assert_eq!(f.verdict, "failed");
        assert!(!f.probe.ok && f.probe.error.as_deref().unwrap().contains("model.onnx"));
        assert_eq!(f.embedder.dim, None);
        // The summary never carries the probe's error (a path).
        assert_eq!(
            f.summary(),
            "FAILED · bundled bge-small-en-v1.5 (dim unknown) · the probe embed failed · \
             mismatched: coder/index/chunks, notes/items"
        );
        let a = embed_check(CHECK_ASSUMED).unwrap();
        assert_eq!(a.tables[0].model, None);
        assert_eq!(a.mismatched(), ["notes/items"]);
        // Nulls and an empty table, from kludge-99's field rules.
        let e = embed_check(
            r#"{"embedder":{"backend":"ollama","dim":null,"model":"m"},"fix":null,
                "probe":{"dim":null,"error":null,"ms":3,"ok":true},
                "tables":[{"table":"notes/items","rows":0,"dim":null,"model":null,
                           "backend":null,"verdict":"empty","detail":""}],
                "verdict":"ok"}"#,
        )
        .unwrap();
        assert_eq!(
            e.lines(None),
            [
                "embedder  ollama m (dim unknown), probe ok in 3 ms",
                "empty     notes/items  0 rows  dim unknown  model unknown",
                "verdict   ok"
            ]
        );
        assert!(embed_check("not json").is_err());
    }

    #[test]
    fn embeddings_check_text_reads_as_one_line() {
        assert_eq!(
            check_text_summary(R68_CHECK_TEXT).as_deref(),
            Some("ok · ollama nomic-embed-text (768-dim)")
        );
        assert_eq!(
            check_text_summary(R68_CHECK_MISMATCH_TEXT).as_deref(),
            Some(
                "MISMATCH - tables written by another model: coder/index/chunks, notes/items · \
                 ollama llama3.2:1b (2048-dim)"
            )
        );
        assert!(
            check_text_summary(R68_CHECK_FAILED_TEXT)
                .unwrap()
                .starts_with("FAILED - bundled embedder init: missing ")
        );
        assert_eq!(check_text_summary("anything else"), None);
    }

    #[test]
    fn server_status_6_8_reads_the_embedder_its_tables_and_the_reembed() {
        let st = server_status(R68_STATUS);
        assert!(st.running);
        assert_eq!(
            st.embedder.as_deref(),
            Some("ollama nomic-embed-text (dim unknown), remote")
        );
        assert_eq!(
            st.tables,
            [
                ("coder/index/chunks".to_string(), "ok".to_string()),
                ("notes/items".to_string(), "ok".to_string())
            ]
        );
        assert!(!st.reembedding());
        assert_eq!(st.reembed_line(None, true), None);
        assert_eq!(
            st.summary(),
            "running · embeddings ollama nomic-embed-text (dim unknown), remote"
        );
        let q = server_status(R68_STATUS_QUEUED);
        assert!(q.reembedding());
        assert_eq!(
            q.reembed_line(Some(NOTES_TABLE), false).as_deref(),
            Some("notes/items is queued to re-embed…")
        );
        assert_eq!(q.reembed_line(Some(CODE_TABLE), true), None);
        let r = server_status(R68_STATUS_REEMBEDDING);
        assert!(r.reembedding());
        assert_eq!(
            r.tables[1],
            (
                "notes/items".to_string(),
                "MISMATCH - re-embedding 77/404".to_string()
            )
        );
        assert_eq!(
            r.notice.as_deref(),
            Some("re-embedding notes/items for nomic-embed-text: 77/404")
        );
        assert_eq!(
            r.reembed_line(Some(NOTES_TABLE), false).as_deref(),
            Some("re-embedding notes/items for nomic-embed-text: 19% (77/404)…")
        );
        // The code index's own re-embed, only when asked for.
        assert_eq!(r.reembed_line(Some(CODE_TABLE), false), None);
        assert_eq!(
            r.reembed_line(Some(CODE_TABLE), true).as_deref(),
            Some("code index: re-embedding (1/1) (fakeproj)…")
        );
        let d = server_status(R68_STATUS_REEMBEDDED);
        assert!(!d.reembedding());
        assert_eq!(
            d.notice.as_deref(),
            Some(
                "re-embedded for nomic-embed-text - the code index (1 repo queued), 404 notes (9s)"
            )
        );
        assert_eq!(d.reembed_line(None, true), None);
        let off = server_status(R68_STATUS_OFF);
        assert!(!off.running);
        assert_eq!(off.summary(), "not running");
        // Waiting (from Kludge's format: `re-embed waiting - <why>`).
        let w = server_status(
            "kludge server: running (pid 1, kludge 6.8.0, protocol v18)\n  \
             embeddings: ollama nomic-embed-text (768-dim), remote\n    \
             notes/items  3 rows  2048-dim  llama3.2:1b  MISMATCH - waiting: embedder down\n  \
             threads: 9\n  embeddings: re-embed waiting - embedder down\n",
        );
        assert!(w.reembedding());
        assert_eq!(
            w.reembed_line(Some(NOTES_TABLE), false).as_deref(),
            Some("re-embed of notes/items waiting: embedder down")
        );
    }

    #[test]
    fn the_fallback_note_6_8_is_one_line_that_offers_the_check() {
        let n = stderr_note(R68_FALLBACK).unwrap();
        assert_eq!(
            n,
            "kludge: vectors unavailable: error sending request for url \
             (http://localhost:1/api/embeddings); text matches only"
        );
        assert!(embed_trouble(&n));
    }

    // ───────── 3.14.0: Kludge 6.10.0's `ask` ─────────

    #[test]
    fn ask_jsonl_is_text_then_sources_then_done_or_an_error() {
        let ev: Vec<AskEvent> = include_str!("../testdata/kludge-ask.jsonl")
            .lines()
            .filter_map(ask_event)
            .collect();
        assert_eq!(ev.len(), 13, "every line read");
        let text: String = ev
            .iter()
            .filter_map(|e| match e {
                AskEvent::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.starts_with("The fibonacci helper adds"));
        let AskEvent::Source(code) = &ev[8] else {
            panic!("{:?}", ev[8])
        };
        assert_eq!(
            (
                code.kind.as_str(),
                code.reference.as_str(),
                code.shown_score()
            ),
            ("code", "fakeproj:main.py:8-9  ping", Some(0.6585))
        );
        // A note's fused score and an HTTP row's 0 are not shown.
        let AskEvent::Source(note) = &ev[6] else {
            panic!()
        };
        assert_eq!((note.score, note.shown_score()), (Some(0.0328), None));
        assert_eq!(
            ev[12],
            AskEvent::Done {
                agent: Some("echo".into())
            }
        );
        assert_eq!(
            ask_event(include_str!("../testdata/kludge-ask-no-agent.jsonl")),
            Some(AskEvent::Error(
                "no agent configured: set [search] ask_agent or add an [[agents]] entry".into()
            ))
        );
        assert_eq!(ask_event("sources: none"), None);
        assert_eq!(ask_event(r#"{"type":"later","x":1}"#), None);
    }

    #[test]
    fn ask_refs_name_a_file_and_line_or_a_history_entry() {
        assert_eq!(
            code_ref("fakeproj:main.py:1-5  fibonacci"),
            Some(("fakeproj", "main.py", 1, Some("fibonacci")))
        );
        assert_eq!(
            code_ref("fakeproj:settings_fake.py:4-4"),
            Some(("fakeproj", "settings_fake.py", 4, None))
        );
        assert_eq!(
            code_ref("web:src/a b.rs:10-20  impl X for Y"),
            Some(("web", "src/a b.rs", 10, Some("impl X for Y")))
        );
        assert_eq!(code_ref("Ping endpoint"), None);
        assert_eq!(code_ref("main.py:1-5"), None, "no root name");
        assert_eq!(
            http_ref_id("GET http://127.0.0.1:18080/ping  #1793849043217181"),
            Some("1793849043217181")
        );
        assert_eq!(http_ref_id("GET http://h/x#frag"), None);
        // An HTTP ref without an id is a row that says so.
        let s = AskSource {
            kind: "http".into(),
            reference: "GET http://h/x".into(),
            score: Some(0.0),
            root: None,
        };
        assert!(matches!(
            ask_source(&s, &[]).row.item,
            Item::AskSource { .. }
        ));
        assert_eq!(ask_source(&s, &[]).score, None);
    }

    #[test]
    fn ask_is_known_from_its_help_and_its_agent_from_the_config() {
        assert!(ask_known(include_str!("../testdata/kludge-ask-help.txt")));
        assert!(!ask_known(include_str!("../testdata/kludge-old-ask.txt")));
        assert!(!ask_known("error: unrecognized subcommand 'ask'"));
        let cfg = include_str!("../testdata/kludge-config-search.toml");
        assert_eq!(ask_agent(cfg), Some(String::new()));
        assert_eq!(
            ask_agent("[chat]\nask_agent = \"no\"\n[search]\nask_agent = \"echo\" # here\n"),
            Some("echo".into())
        );
        assert_eq!(ask_agent("[chat]\nask_agent = \"no\"\n"), None);
        assert_eq!(
            ask_failure("no profile `nope`"),
            "no profile `nope`: Kludge has no such profile; pick another under Profile"
        );
        assert_eq!(
            ask_failure("ask: the agent stopped without an answer"),
            "the agent stopped without an answer"
        );
    }

    // ───────── 3.14.0: Kludge 6.11.0 (scratch store, real output) ─────────

    const R611_STATUS: &str = include_str!("../testdata/kludge-6.11-server-status.json");
    const R611_STATUS_REEMBEDDING: &str =
        include_str!("../testdata/kludge-6.11-server-status-reembedding.json");
    const R611_STATUS_REEMBEDDING_TXT: &str =
        include_str!("../testdata/kludge-6.11-server-status-reembedding.txt");
    const R611_STATUS_OFF: &str = include_str!("../testdata/kludge-6.11-server-status-off.json");

    #[test]
    fn server_status_json_6_11_reads_as_the_text_does() {
        let idle = server_status_json(R611_STATUS).unwrap();
        assert!(idle.running && !idle.reembedding());
        assert_eq!(
            idle.embedder.as_deref(),
            Some("ollama nomic-embed-text (dim unknown), remote")
        );
        assert_eq!(
            idle.tables,
            [
                ("coder/index/chunks".to_string(), "ok".to_string()),
                ("notes/items".to_string(), "ok".to_string())
            ]
        );
        assert_eq!(
            idle.summary(),
            "running · embeddings ollama nomic-embed-text (dim unknown), remote"
        );
        let r = server_status_json(R611_STATUS_REEMBEDDING).unwrap();
        assert!(r.reembedding());
        assert_eq!(
            r.tables[1],
            (
                "notes/items".to_string(),
                "re-embedding 153/403".to_string()
            )
        );
        assert_eq!(
            r.notice.as_deref(),
            Some("re-embedding notes/items for llama3.2:1b: 153/403")
        );
        assert_eq!(
            r.index.as_deref(),
            Some("re-embedding (1/2 repos, 152/307 chunks)")
        );
        assert_eq!(
            r.reembed_line(Some(NOTES_TABLE), false).as_deref(),
            Some("re-embedding notes/items for llama3.2:1b: 37% (153/403)…")
        );
        // The code index's table, from its own progress (no notice names
        // it), only when asked for: a code search has Kludge's own note.
        assert_eq!(r.reembed_line(Some(CODE_TABLE), false), None);
        assert_eq!(
            r.reembed_line(Some(CODE_TABLE), true).as_deref(),
            Some("code index: re-embedding (1/2 repos, 152/307 chunks)…")
        );
        // The text of the same moment says the same.
        let t = server_status(R611_STATUS_REEMBEDDING_TXT);
        assert_eq!((t.running, t.reembedding()), (true, true));
        assert_eq!(t.tables[1].1, "re-embedding 153/403");
        assert_eq!(t.notice, r.notice);
        assert_eq!(
            server_status_json(R611_STATUS_OFF).unwrap(),
            ServerStatus::default()
        );
        // An older Kludge's text is not its JSON (read as text then).
        assert!(server_status_json(R68_STATUS).is_err());
        assert!(server_status_json("[]").is_err());
        // A queued or waiting table (kludge-99's field rules).
        let q = server_status_json(
            r#"{"server":{"pid":1},"tables":[{"table":"notes/items","verdict":"mismatch","state":"queued"}],"reembed":{"running":false,"table":"notes/items","model":"m","done":0,"total":9,"state":"waiting: the embedder is busy"}}"#,
        )
        .unwrap();
        assert_eq!(q.tables[0].1, "MISMATCH - queued");
        assert_eq!(
            q.reembed_line(Some(NOTES_TABLE), false).as_deref(),
            Some("notes/items is queued to re-embed…")
        );
        assert_eq!(
            q.notice.as_deref(),
            Some("re-embed waiting - the embedder is busy")
        );
    }

    #[test]
    fn embeddings_check_6_11_reembedding_is_healthy_and_in_progress() {
        let c = embed_check(include_str!(
            "../testdata/kludge-6.11-embeddings-check-reembedding.json"
        ))
        .unwrap();
        assert_eq!(
            (c.verdict.as_str(), c.server, c.fix.as_deref()),
            ("reembedding", Some(true), None)
        );
        assert!(c.mismatched().is_empty(), "not a mismatch");
        assert_eq!(
            c.summary(),
            "re-embedding · ollama llama3.2:1b (2048-dim) · coder/index/chunks 49% (153/307), \
             notes/items 37% (153/403)"
        );
        let l = c.lines(None);
        assert_eq!(
            l[1],
            "re-embed  coder/index/chunks  153 rows  2048-dim  llama3.2:1b: 49% (153/307)…"
        );
        assert_eq!(
            l[3],
            "verdict   re-embedding by the server: coder/index/chunks 49% (153/307), notes/items \
             37% (153/403)"
        );
        assert!(l[4].starts_with("fix       none needed"));
        assert_eq!(l.len(), 5);
    }

    #[test]
    fn vector_searches_6_11_mark_their_text_fallback_rows() {
        let n = note_scored(include_str!(
            "../testdata/kludge-6.11-notes-related-fallback.json"
        ))
        .unwrap();
        assert_eq!(n.len(), 3);
        assert!(n.iter().all(|h| h.text_only && h.score.is_none()));
        assert_eq!(n[0].row.hint, "text");
        let k = kg_scored(include_str!(
            "../testdata/kludge-6.11-kg-search-fallback.json"
        ))
        .unwrap();
        assert!(k[0].text_only && k[0].score.is_none());
        assert!(k[0].row.hint.ends_with("  text"), "{}", k[0].row.hint);
        // A partial answer during a re-embed has no `vectors` field: scores.
        let p = kg_scored(include_str!(
            "../testdata/kludge-6.11-kg-search-partial.json"
        ))
        .unwrap();
        assert!(p.iter().all(|h| !h.text_only && h.score.is_some()));
        // The fallback line is the note, also after the bundled model's
        // load line.
        let fall = include_str!("../testdata/kludge-6.11-notes-related-fallback-stderr.txt");
        assert!(
            stderr_note(fall)
                .unwrap()
                .starts_with("kludge: vectors unavailable: sqlite")
        );
        let loaded =
            format!("kludge: embeddings: loaded bundled model bge-small-en-v1.5 (812 ms)\n{fall}");
        assert_eq!(stderr_note(&loaded), stderr_note(fall));
        assert!(embed_trouble(&stderr_note(fall).unwrap()));
    }

    #[test]
    fn db_list_6_11_keeps_a_tables_reembed_in_its_hint() {
        let t = db_tables(include_str!("../testdata/kludge-6.11-db-list.txt"));
        let names: Vec<&str> = t.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(names.len(), 14);
        assert!(names.contains(&"vec/reembed"));
        assert_eq!(
            t[0].hint,
            "288 rows  2.3 MiB  (2048-dim, llama3.2:1b, re-embedding 288/307)"
        );
        // A table being rebuilt (kludge-99's form).
        let d = db_tables("notes/items  0  0 B  (dropped, llama3.2:1b, re-embedding 0/302)\n");
        assert_eq!(
            d[0].hint,
            "0 rows  0 B  (dropped, llama3.2:1b, re-embedding 0/302)"
        );
    }

    // ───────── 3.14.3: Kludge 6.12.0 (scratch store, real output) ─────────

    #[test]
    fn a_6_12_code_source_carries_its_root_and_opens_without_kg_roots() {
        let ev: Vec<AskEvent> = include_str!("../testdata/kludge-6.12-ask.jsonl")
            .lines()
            .filter_map(ask_event)
            .collect();
        assert_eq!(ev.len(), 12, "every line read");
        let AskEvent::Source(code) = &ev[5] else {
            panic!("{:?}", ev[5])
        };
        assert_eq!(
            code.root.as_deref(),
            Some("/tmp/pluck-scratch/code/fakeproj")
        );
        // Notes and HTTP sources have none.
        let none: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                AskEvent::Source(s) if s.kind != "code" => Some(s.root.is_none()),
                _ => None,
            })
            .collect();
        assert_eq!(none, [true, true, true]);
        // No `kg roots` needed: the source's own root.
        match ask_source(code, &[]).row.item {
            Item::Hit {
                file, line, show, ..
            } => {
                assert_eq!(file, "/tmp/pluck-scratch/code/fakeproj/main.py");
                assert_eq!(line, 1);
                assert_eq!(show.as_deref(), Some("fakeproj:main.py#fibonacci"));
            }
            other => panic!("{other:?}"),
        }
        // It wins over a listed root of the same name.
        let other = ["/elsewhere/fakeproj".to_string()];
        assert!(matches!(
            ask_source(code, &other).row.item,
            Item::Hit { file, .. } if file.starts_with("/tmp/pluck-scratch/")
        ));
    }

    #[test]
    fn ask_dry_run_names_the_agent_or_says_why_there_is_none() {
        let ok = ask_plan(include_str!("../testdata/kludge-6.12-ask-dry-run.jsonl"));
        let plan = ok.unwrap().unwrap();
        assert_eq!(
            plan,
            AskPlan {
                agent: "echo".into(),
                kind: "echo".into(),
                source: "[search] ask_agent".into()
            }
        );
        assert_eq!(plan.words(), "echo, echo, from [search] ask_agent");
        let default = ask_plan(include_str!(
            "../testdata/kludge-6.12-ask-dry-run-chat-default.jsonl"
        ));
        assert_eq!(default.unwrap().unwrap().source, "chat default");
        assert_eq!(
            ask_plan(include_str!(
                "../testdata/kludge-6.12-ask-dry-run-no-agent.jsonl"
            )),
            Some(Err(
                "no agent configured: set [search] ask_agent or add an [[agents]] entry".into()
            ))
        );
        assert_eq!(
            ask_plan(include_str!(
                "../testdata/kludge-6.12-ask-dry-run-missing-agent.jsonl"
            )),
            Some(Err("no agent `x` in [[agents]] ([search] ask_agent)".into()))
        );
        // The plain form, 6.10.0's refusal and an older Kludge: no plan.
        assert_eq!(
            ask_plan(include_str!("../testdata/kludge-6.12-ask-dry-run.txt")),
            None
        );
        assert_eq!(
            ask_plan(include_str!("../testdata/kludge-ask-usage.txt")),
            None
        );
        assert_eq!(
            ask_plan(include_str!("../testdata/kludge-old-ask.txt")),
            None
        );
    }

    #[test]
    fn history_show_6_12_masks_itself_and_says_so_on_stderr() {
        let masked = include_str!("../testdata/kludge-6.12-history-show.txt");
        let revealed = include_str!("../testdata/kludge-6.12-history-show-reveal.txt");
        assert!(history_masked(include_str!(
            "../testdata/kludge-6.12-history-show-stderr.txt"
        )));
        assert!(!history_masked(""));
        assert!(!history_masked(
            "profile local: secret values masked (--reveal shows them)"
        ));
        // Headers keep their scheme, JSON fields their place; the fake
        // secrets are only in the revealed one.
        for fake in [
            "fake-token-123",
            "fake-cookie-222",
            "fake-body-pass-333",
            "fake-resp-token-456",
            "fake-pass-789",
            "fake-session-abc",
            "fake-resp-key-321",
        ] {
            assert!(!masked.contains(fake) && revealed.contains(fake), "{fake}");
        }
        assert!(masked.contains("Authorization: Bearer ********\n"));
        assert_eq!(
            masked.lines().count(),
            revealed.lines().count(),
            "layout kept"
        );
        // The JSON says it too: `masked` on show and on each list row.
        let show: Value =
            serde_json::from_str(include_str!("../testdata/kludge-6.12-history-show.json"))
                .unwrap();
        assert_eq!(show["masked"], true);
        let list: Vec<Value> =
            serde_json::from_str(include_str!("../testdata/kludge-6.12-history.json")).unwrap();
        assert!(
            list.iter().all(|r| r["masked"] == true
                && !r["snippet"].as_str().unwrap().contains("fake-resp-token"))
        );
        // 6.12.0's `http show` no longer masks an empty value; Cookie is
        // masked.
        let show = include_str!("../testdata/kludge-6.12-http-show.txt");
        assert!(show.contains("X-Session-Token: \n") && show.contains("Cookie: ********\n"));
        assert_eq!(
            secret_span("X-Session-Token: "),
            None,
            "Pluck never masked it"
        );
    }

    // Kludge 7.0.0's lines for a store that did not open, written from
    // the announced shapes (each one line, exit 1).
    const KEYCHAIN_NONE: &str = include_str!("../testdata/kludge-7.0-keychain-none-stderr.txt");
    const KEYCHAIN_LOCKED: &str = include_str!("../testdata/kludge-7.0-keychain-locked-stderr.txt");
    const KEYCHAIN_DENIED: &str = include_str!("../testdata/kludge-7.0-keychain-denied-stderr.txt");
    const KEYCHAIN_OSSTATUS: &str =
        include_str!("../testdata/kludge-7.0-keychain-osstatus-stderr.txt");
    const ENCRYPT_REFUSED: &str = include_str!("../testdata/kludge-7.0-encrypt-refused-stderr.txt");
    const NO_KEY: &str = include_str!("../testdata/kludge-7.0-no-key-stderr.txt");
    const WRONG_KEY: &str = include_str!("../testdata/kludge-7.0-wrong-key-stderr.txt");

    #[test]
    fn a_store_that_did_not_open_7_0_is_said_in_kludges_words_or_the_restart_hint() {
        // The Keychain unavailable: the line as Kludge printed it.
        for (said, why) in [
            (KEYCHAIN_NONE, "no Keychain on this platform"),
            (KEYCHAIN_DENIED, "access denied"),
            (KEYCHAIN_OSSTATUS, "OSStatus -25308"),
        ] {
            let line = format!(
                "kludge: the store key is in the macOS Keychain, which is unavailable \
                 here ({why}); the store stays closed"
            );
            assert_eq!(said.trim(), line);
            assert_eq!(store_closed(said), Some(line.clone()), "{why}");
            assert!(store_is_closed(&line));
        }
        // Locked: what unlocks it after the line.
        assert_eq!(
            store_closed(KEYCHAIN_LOCKED).as_deref(),
            Some(
                "kludge: the store key is in the macOS Keychain, which is unavailable here \
                 (keychain locked); the store stays closed. Unlock the login keychain (or \
                 log in) and try again."
            )
        );
        // Coloured, or after another line, it is still told.
        assert_eq!(
            store_closed(&format!("note\n\x1b[31m{}\x1b[0m", KEYCHAIN_NONE.trim())),
            store_closed(KEYCHAIN_NONE)
        );
        // The one-time encryption refused: the restart, which Pluck never
        // runs itself.
        assert_eq!(
            store_closed(ENCRYPT_REFUSED).as_deref(),
            Some("Kludge needs a restart to encrypt its store: kludge server restart")
        );
        assert!(store_is_closed(RESTART));
        // No key in this Mac's Keychain, a key that does not open it: the
        // line itself (it names `db recover` and `db import`).
        for said in [NO_KEY, WRONG_KEY] {
            assert_eq!(store_closed(said).as_deref(), Some(said.trim()));
            assert!(said.contains("kludge db recover") && said.contains("kludge db import"));
        }
        // 7.1.0 headless: the unlock hint, never the bare failure.
        let unlock = include_str!("../testdata/kludge-7.1-cannot-read-key-stderr.txt");
        assert_eq!(
            store_closed(unlock).as_deref(),
            Some("Open a terminal and run `kludge db unlock`")
        );
        assert!(store_is_closed(UNLOCK_IN_TERMINAL));
        // Any other line: not this, and shown as before.
        for other in [
            "kludge: notes search: nothing matches `zzzz`",
            "db rows: no table `x/y`",
            "the store key is somewhere else",
            "",
        ] {
            assert_eq!(store_closed(other), None, "{other}");
            assert!(!store_is_closed(other));
        }
        assert_eq!(
            error_text("kludge: db rows: no table `x/y`\n"),
            "kludge: db rows: no table `x/y`"
        );
    }
}

#[cfg(test)]
mod linux_closed {
    use super::{store_closed, store_is_closed};

    /// Kludge 8.10.0's Linux refusals are shown as they are (3.38.0).
    #[test]
    fn kludge_linux_store_lines_read_as_closed() {
        for line in [
            "kludge: no Secret Service (start gnome-keyring); the store stays closed",
            "kludge: the store key is in the Secret Service, which is unavailable here (no Secret Service); the store stays closed",
            "kludge: the store is encrypted but this machine's Secret Service has no key for it (account db-key); restore it with: kludge db recover, or kludge db import <export>",
            "kludge: this machine's Secret Service key does not open the store (account db-key-0123456789ab); restore it with: kludge db recover, or kludge db import <export>",
        ] {
            assert_eq!(store_closed(line).as_deref(), Some(line), "{line}");
            assert!(store_is_closed(line));
        }
    }
}
