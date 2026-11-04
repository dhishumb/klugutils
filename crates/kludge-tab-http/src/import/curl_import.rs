//! `kludge http import --curl`: one curl command into a named collection
//! and folder ([`import_curl`]), and the parse-only preview the CLI's
//! `--dry-run` prints ([`preview_curl`]).
//!
//! Placement ([`place_request`], shared with a path import of a file
//! holding a curl command): the collection is `--collection` (default
//! [`CURL_COLLECTION`]; an existing one matched exactly, then in any
//! case) and made when missing; the folder is `--folder a/b` (each level
//! matched in any case, made when missing); the name is `--name`, else
//! `METHOD /path`. A name already used in that folder (any case) is
//! refused when it was given with `--name`, made unique (`name (2)`) when
//! it is the default; `replace` overwrites that request where it stands.
//!
//! The preview masks by the store's one rule (`kludge_storage::mask_value`:
//! a `{key, value}` pair by `is_masked_var`, the credential headers, a
//! secret-looking JSON field), so a dry run never prints a credential.

use std::sync::Arc;

use kludge_storage::{KvStore, MASK, Shown, mask_value};
use serde::Serialize;

use super::{CURL_COLLECTION, save_row, unique_name};
use crate::{AuthKind, BodyKind, Collection, SavedRequest};

/// At most this many characters of a body in a preview (`...` included).
pub const PREVIEW_CHARS: usize = 200;

/// Where a curl import goes and what it is called (the CLI's flags).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CurlImportOpts {
    /// `None` = [`CURL_COLLECTION`].
    pub collection: Option<String>,
    /// `a/b`; `None` = the collection's root.
    pub folder: Option<String>,
    /// `None` = `METHOD /path`.
    pub name: Option<String>,
    /// Overwrite a request of that name in that folder.
    pub replace: bool,
}

impl CurlImportOpts {
    /// The options tidied (trimmed; a folder without leading / trailing
    /// `/`, an empty one dropped), or why they are unusable: an empty
    /// collection or name, a collection name with `/`, an empty folder
    /// level (`a//b`). The message names the flag.
    pub fn checked(&self) -> Result<CurlImportOpts, String> {
        let collection = match self.collection.as_deref().map(str::trim) {
            None => None,
            Some("") => return Err("--collection: a name, not empty".into()),
            Some(c) if c.contains('/') => {
                return Err(format!("--collection `{c}`: a collection name has no /"));
            }
            Some(c) => Some(c.to_string()),
        };
        let folder = match self.folder.as_deref().map(|f| f.trim().trim_matches('/')) {
            None | Some("") => None,
            Some(f) => {
                let levels: Vec<&str> = f.split('/').map(str::trim).collect();
                if levels.iter().any(|l| l.is_empty()) {
                    return Err(format!("--folder `{f}`: an empty folder name"));
                }
                Some(levels.join("/"))
            }
        };
        let name = match self.name.as_deref().map(str::trim) {
            None => None,
            Some("") => return Err("--name: a name, not empty".into()),
            Some(n) => Some(n.to_string()),
        };
        Ok(CurlImportOpts {
            collection,
            folder,
            name,
            replace: self.replace,
        })
    }
}

/// What a curl import saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CurlImported {
    /// The collection's name as stored.
    pub collection: String,
    /// `a/b`, `None` at the collection's root.
    pub folder: Option<String>,
    /// The request's name.
    pub name: String,
    /// `collection/folder/name`, exactly as `kludge http ls` prints it.
    pub path: String,
    /// The collection did not exist before.
    pub created_collection: bool,
    /// An existing request was overwritten (`replace`).
    pub replaced: bool,
}

/// Whether `text` is a curl command (the format detection's rule: `curl`
/// then a space, a tab or a line continuation; a leading `$ ` allowed).
pub fn is_curl_command(text: &str) -> bool {
    matches!(super::detect_text(text), Some(super::Format::Curl))
}

/// The request `text` (a curl command) makes, named `METHOD /path`.
pub fn curl_request(text: &str) -> Result<SavedRequest, String> {
    crate::parse_curl(text.trim())
        .map(crate::curl::request_from)
        .ok_or_else(|| "not a curl command kludge reads (it needs a URL)".to_string())
}

/// Parse `text` and save its request where `opts` say (see the module
/// doc). Writes one collection row, nothing else; every session's HTTP
/// tab re-reads on its next poll.
pub fn import_curl(
    kv: &Arc<dyn KvStore>,
    text: &str,
    opts: &CurlImportOpts,
) -> Result<CurlImported, String> {
    let opts = opts.checked()?;
    place_request(kv, curl_request(text)?, &opts)
}

/// `folder` as `c` already spells it, level by level (any case), the rest
/// as given.
fn resolve_folder(c: &Collection, folder: &str) -> String {
    let mut acc = String::new();
    for level in folder.split('/') {
        let want = if acc.is_empty() {
            level.to_string()
        } else {
            format!("{acc}/{level}")
        };
        acc = c
            .folders
            .iter()
            .find(|f| f.eq_ignore_ascii_case(&want))
            .cloned()
            .unwrap_or(want);
    }
    acc
}

/// Save `r` into the collection / folder `opts` name (`opts` already
/// [`CurlImportOpts::checked`]); see the module doc for the name rules.
pub(crate) fn place_request(
    kv: &Arc<dyn KvStore>,
    mut r: SavedRequest,
    opts: &CurlImportOpts,
) -> Result<CurlImported, String> {
    let existing = crate::load_collections(&**kv);
    let want = opts.collection.as_deref().unwrap_or(CURL_COLLECTION);
    let found = existing.iter().position(|c| c.name == want).or_else(|| {
        existing
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(want))
    });
    let created_collection = found.is_none();
    let mut c = match found {
        Some(i) => existing.into_iter().nth(i).unwrap_or_default(),
        None => Collection {
            name: want.to_string(),
            ..Collection::default()
        },
    };
    let folder = opts
        .folder
        .as_deref()
        .map(|f| resolve_folder(&c, f))
        .unwrap_or_default();
    r.folder = folder.clone();
    r.source_path.clear();
    r.source_hash.clear();
    if let Some(n) = &opts.name {
        r.name = n.clone();
    }
    let place = if folder.is_empty() {
        c.name.clone()
    } else {
        format!("{}/{folder}", c.name)
    };
    let clash = c
        .requests
        .iter()
        .position(|x| x.folder == folder && x.name.eq_ignore_ascii_case(&r.name));
    let mut replaced = false;
    match clash {
        Some(i) if opts.replace => {
            c.requests[i] = r.clone();
            replaced = true;
        }
        Some(_) if opts.name.is_some() => {
            return Err(format!(
                "request `{}` already exists in {place} (--replace overwrites it)",
                r.name
            ));
        }
        Some(_) => {
            let taken: Vec<String> = c
                .requests
                .iter()
                .filter(|x| x.folder == folder)
                .map(|x| x.name.clone())
                .collect();
            r.name = unique_name(&r.name, &taken);
            c.requests.push(r.clone());
        }
        None => c.requests.push(r.clone()),
    }
    if !folder.is_empty() && !c.folders.contains(&folder) {
        c.folders.push(folder.clone());
    }
    c.normalize();
    save_row(&**kv, &c)?;
    Ok(CurlImported {
        path: format!("{place}/{}", r.name),
        collection: c.name,
        folder: (!folder.is_empty()).then_some(folder),
        name: r.name,
        created_collection,
        replaced,
    })
}

/// One header or query pair of a preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewVar {
    pub key: String,
    /// `********` when `masked`.
    pub value: String,
    pub masked: bool,
}

/// A preview's body: `kind` is `json` / `form` / `text` / `none`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewBody {
    pub kind: &'static str,
    /// At most [`PREVIEW_CHARS`] characters, secrets masked.
    pub preview: String,
}

/// What a curl command would import, nothing written (`--dry-run`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CurlPreview {
    pub method: String,
    /// Without the query (that is `query`); a password in it masked.
    pub url: String,
    /// The name it would get: the one given, else `METHOD /path`.
    pub name: String,
    pub headers: Vec<PreviewVar>,
    pub query: Vec<PreviewVar>,
    pub body: PreviewBody,
    /// `bearer` / `basic`, else `None`.
    pub auth: Option<&'static str>,
}

impl CurlPreview {
    /// Whether anything was masked.
    pub fn masked(&self) -> bool {
        self.headers.iter().chain(&self.query).any(|v| v.masked)
            || self.body.preview.contains(MASK)
            || self.url.contains(MASK)
    }
}

/// Parse `text` and describe the request it makes, secrets masked; `name`
/// is the name it would be given (`None` = `METHOD /path`).
pub fn preview_curl(text: &str, name: Option<&str>) -> Result<CurlPreview, String> {
    let r = curl_request(text)?;
    let vars = |rows: &[crate::KvPair]| -> Vec<PreviewVar> {
        rows.iter()
            .map(|p| masked_var(&p.key, &p.value, p.secret))
            .collect()
    };
    let auth = if r.auth.kind == AuthKind::Basic {
        Some("basic")
    } else {
        r.headers
            .iter()
            .filter(|h| h.key.eq_ignore_ascii_case("authorization"))
            .find_map(|h| {
                let v = h.value.trim_start().to_ascii_lowercase();
                if v.starts_with("bearer ") {
                    Some("bearer")
                } else if v.starts_with("basic ") {
                    Some("basic")
                } else {
                    None
                }
            })
    };
    Ok(CurlPreview {
        method: r.method.clone(),
        url: mask_userinfo(&r.url),
        name: name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map_or_else(|| r.name.clone(), str::to_string),
        headers: vars(&r.headers),
        query: vars(&r.params),
        body: body_preview(&r),
        auth,
    })
}

/// `key = value` by the store's masking rule (`mask_value` over a
/// var-shaped object: flagged, `is_secret_key`, or a credential header).
fn masked_var(key: &str, value: &str, secret: bool) -> PreviewVar {
    let obj = serde_json::json!({ "key": key, "value": value, "secret": secret });
    let masked = mask_value("", obj.to_string().as_bytes()).masked;
    PreviewVar {
        key: key.to_string(),
        value: if masked {
            MASK.to_string()
        } else {
            value.to_string()
        },
        masked,
    }
}

/// `scheme://user:password@host...` with the password masked.
fn mask_userinfo(url: &str) -> String {
    let Some(i) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[i + 3..];
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some(at) = rest[..auth_end].rfind('@') else {
        return url.to_string();
    };
    match rest[..at].split_once(':') {
        Some((user, pass)) if !pass.is_empty() => {
            format!("{}{user}:{MASK}{}", &url[..i + 3], &rest[at..])
        }
        _ => url.to_string(),
    }
}

/// `s` cut to [`PREVIEW_CHARS`] characters (`...` the last three).
fn cut(s: &str) -> String {
    if s.chars().count() <= PREVIEW_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(PREVIEW_CHARS - 3).collect();
    out.push_str("...");
    out
}

/// JSON text with its secret fields masked, compact; `None` when it does
/// not parse.
fn json_preview(text: &str) -> Option<String> {
    match mask_value("", text.trim().as_bytes()).shown {
        Shown::Json(v) if v.is_object() || v.is_array() => serde_json::to_string(&v).ok(),
        _ => None,
    }
}

/// `k=v&k=v` pairs (undecoded) with secret values masked; `None` when
/// `text` is not shaped like that.
fn form_preview(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    let pairs: Vec<(&str, &str)> = t
        .split('&')
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .collect();
    if pairs.iter().any(|(k, _)| k.is_empty()) || !t.contains('=') {
        return None;
    }
    Some(form_pairs(pairs.into_iter()))
}

fn form_pairs<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    pairs
        .map(|(k, v)| {
            let v = masked_var(k, v, false).value;
            format!("{k}={v}")
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The body's kind and a short preview, secrets masked.
fn body_preview(r: &SavedRequest) -> PreviewBody {
    let body = |kind, preview: String| PreviewBody {
        kind,
        preview: cut(&preview),
    };
    let ct = r.body_content_type.to_ascii_lowercase();
    match r.body_kind {
        BodyKind::None => body("none", String::new()),
        BodyKind::Form => body(
            "form",
            form_pairs(
                r.body_form
                    .iter()
                    .map(|p| (p.key.as_str(), p.value.as_str())),
            ),
        ),
        BodyKind::Multipart => {
            let rows: Vec<(String, String)> = r
                .body_multipart
                .iter()
                .map(|m| {
                    let v = if m.is_file {
                        format!("@{}", m.value)
                    } else {
                        m.value.clone()
                    };
                    (m.name.clone(), v)
                })
                .collect();
            body(
                "form",
                form_pairs(rows.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
            )
        }
        BodyKind::Json => match json_preview(&r.body) {
            Some(p) => body("json", p),
            None => body("text", r.body.clone()),
        },
        BodyKind::Raw | BodyKind::GraphQL => {
            if r.body.trim().is_empty() {
                return body("none", String::new());
            }
            let json_ct = ct.contains("json");
            let form_ct = ct.contains("x-www-form-urlencoded");
            if (json_ct || ct.is_empty())
                && let Some(p) = json_preview(&r.body)
            {
                return body("json", p);
            }
            if (form_ct || ct.is_empty())
                && let Some(p) = form_preview(&r.body)
            {
                return body("form", p);
            }
            body("text", r.body.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (std::path::PathBuf, Arc<dyn KvStore>) {
        let dir = super::super::scratch_dir("curl-import");
        let kv: Arc<dyn KvStore> =
            Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        (dir, kv)
    }

    fn opts(c: Option<&str>, f: Option<&str>, n: Option<&str>, replace: bool) -> CurlImportOpts {
        CurlImportOpts {
            collection: c.map(String::from),
            folder: f.map(String::from),
            name: n.map(String::from),
            replace,
        }
    }

    #[test]
    fn the_options_are_checked_and_tidied() {
        let o = opts(Some(" api "), Some("/a/ b /"), Some(" list "), false)
            .checked()
            .unwrap();
        assert_eq!(o, opts(Some("api"), Some("a/b"), Some("list"), false));
        assert_eq!(
            opts(None, Some(" / "), None, false)
                .checked()
                .unwrap()
                .folder,
            None
        );
        for bad in [
            opts(Some(""), None, None, false),
            opts(Some("a/b"), None, None, false),
            opts(None, Some("a//b"), None, false),
            opts(None, None, Some("  "), false),
        ] {
            assert!(bad.checked().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_name_folder_and_collection_place_the_request() {
        let (dir, kv) = store();
        let cmd = "curl -X POST https://api.example.com/v1/items -d '{\"a\":1}'";
        let done = import_curl(&kv, cmd, &opts(Some("Shop"), Some("a/b"), None, false)).unwrap();
        assert_eq!(done.path, "Shop/a/b/POST /v1/items");
        assert!(done.created_collection);
        // The same folder in another case, the collection too: reused.
        let done = import_curl(
            &kv,
            "curl https://api.example.com/v1/items",
            &opts(Some("shop"), Some("A/B"), Some("list"), false),
        )
        .unwrap();
        assert_eq!(
            (
                done.collection.as_str(),
                done.folder.as_deref(),
                done.path.as_str()
            ),
            ("Shop", Some("a/b"), "Shop/a/b/list")
        );
        assert!(!done.created_collection);
        let c = crate::load_collections(&*kv);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].folders, ["a", "a/b"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_default_name_is_made_unique_a_given_one_is_refused() {
        let (dir, kv) = store();
        let cmd = "curl https://h.test/x";
        let o = CurlImportOpts::default();
        assert_eq!(import_curl(&kv, cmd, &o).unwrap().name, "GET /x");
        assert_eq!(import_curl(&kv, cmd, &o).unwrap().name, "GET /x (2)");
        let named = opts(None, None, Some("get x"), false);
        import_curl(&kv, cmd, &named).unwrap();
        let e = import_curl(&kv, "curl https://h.test/y", &named).unwrap_err();
        assert_eq!(
            e,
            "request `get x` already exists in curl (--replace overwrites it)"
        );
        let done = import_curl(
            &kv,
            "curl https://h.test/y",
            &opts(None, None, Some("GET X"), true),
        )
        .unwrap();
        assert!(done.replaced);
        let c = &crate::load_collections(&*kv)[0];
        let urls: Vec<(&str, &str)> = c
            .requests
            .iter()
            .map(|r| (r.name.as_str(), r.url.as_str()))
            .collect();
        assert_eq!(
            urls,
            [
                ("GET /x", "https://h.test/x"),
                ("GET /x (2)", "https://h.test/x"),
                ("GET X", "https://h.test/y")
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_preview_masks_and_names_the_auth() {
        let p = preview_curl(
            "curl -X POST 'https://u:pw@h.test/login?api_key=k1&page=2' \
             -H 'Authorization: Bearer t0k' -H 'Accept: application/json' \
             -H 'Content-Type: application/json' \
             -d '{\"user\":\"me\",\"password\":\"hunter2\"}'",
            None,
        )
        .unwrap();
        assert_eq!(p.method, "POST");
        assert_eq!(p.url, "https://u:********@h.test/login");
        assert_eq!(p.name, "POST /login");
        assert_eq!(p.auth, Some("bearer"));
        assert_eq!(
            p.query,
            [
                PreviewVar {
                    key: "api_key".into(),
                    value: MASK.into(),
                    masked: true
                },
                PreviewVar {
                    key: "page".into(),
                    value: "2".into(),
                    masked: false
                }
            ]
        );
        assert!(p.headers[0].masked && p.headers[0].value == MASK);
        assert!(!p.headers[1].masked);
        assert_eq!(p.body.kind, "json");
        assert_eq!(p.body.preview, r#"{"password":"********","user":"me"}"#);
        assert!(p.masked());
        let text = serde_json::to_string(&p).unwrap();
        for secret in ["k1", "t0k", "hunter2", "pw@"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }

        let p = preview_curl("curl -u me:pw https://h.test/", Some("root")).unwrap();
        assert_eq!((p.auth, p.name.as_str()), (Some("basic"), "root"));
        assert_eq!(p.body.kind, "none");
        let p = preview_curl("curl -H 'Authorization: Basic eA==' https://h.test/", None).unwrap();
        assert_eq!(p.auth, Some("basic"));
        let p = preview_curl("curl -d 'a=1&password=x' https://h.test/f", None).unwrap();
        assert_eq!(p.auth, None);
        assert_eq!(
            (p.body.kind, p.body.preview.as_str()),
            ("form", "a=1&password=********")
        );
        let long = format!("curl -d '{}' https://h.test/t", "word ".repeat(100));
        let p = preview_curl(&long, None).unwrap();
        assert_eq!(p.body.kind, "text");
        assert_eq!(p.body.preview.chars().count(), PREVIEW_CHARS);
        assert!(p.body.preview.ends_with("..."));
        assert!(preview_curl("curl -s", None).is_err());
    }
}
