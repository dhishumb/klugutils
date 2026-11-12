//! Import from a link (3.24.0, plan `docs/plans/pluck-run-debug-http.md`):
//! "on the http tab can we get a way to import a colletion using swagger
//! link? http://localhost:8000/docs example". HTTP's `Import from a
//! link…` row is a query level: the link typed or pasted, then Enter runs
//! `kludge http import <url> --json` (Kludge 7.7.0), the URL its own
//! argument. Its `--json` answer reads `Imported <collection>: N added, N
//! updated, N removed, N kept`, and Enter on that opens the collection.
//!
//! Exit 3 is a 401 or 403 (one stderr line): the level then offers the
//! profile's token presets (`http presets --json`, each with its expiry;
//! one that does not resolve dim, with Kludge's reason, never picked)
//! and "Paste a token". A preset retries with `--preset <PREFIX>`. A
//! pasted token goes in the panel's field as a password (the token-like
//! clip copied last already in it, masked: `ClipToken`), then on stdin
//! with `--token -`: never in argv, never in the log, never saved.
//!
//! Edit and send's Auth row (`edit.rs`) uses the same presets and clip.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::app::Row;
use crate::command::Failure;
use crate::sources::Waker;
use crate::sources::cli::{self, Runner, log_line, verb_of};
use crate::sources::kludge::{
    Built, INFO_ID, Item, KLUDGE_MASK, KludgeSource, LIST_TIMEOUT, Payload, TOOL, Target, call,
    now_secs, parse,
};

/// The first Kludge that imports from a link (`http import <url>
/// --json`, exit 3 on a 401 or 403) and takes `"auth"` in `--edit -`.
pub const LINK: (u32, u32, u32) = (7, 7, 0);
/// What the row and its level say with an older Kludge.
pub const LINK_OLDER: &str = "needs Kludge 7.7.0";
/// The level's prompt.
pub const PROMPT: &str = "type or paste a link (http://localhost:8000/docs), then Enter";
/// `http import <url>` fetches the definition: a slow server is waited
/// for this long.
const IMPORT_TIMEOUT: Duration = Duration::from_secs(60);
/// Kludge's exit for a 401 or 403 from the link.
pub const AUTH_EXIT: i32 = 3;
/// What a pasted token that is still Kludge's mask is told.
pub const MASKED_TOKEN: &str = "a token, not ******** (paste the real one)";

/// `http import <url> --json`'s answer (Kludge 7.7.0).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LinkImported {
    pub collection: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub definition: String,
    #[serde(default)]
    pub created: bool,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub added: u64,
    #[serde(default)]
    pub updated: u64,
    #[serde(default)]
    pub removed: u64,
    #[serde(default)]
    pub kept: u64,
    #[serde(default)]
    pub paths: Vec<String>,
}

impl LinkImported {
    /// `Imported <collection>: N added, N updated, N removed, N kept`.
    pub fn line(&self) -> String {
        format!(
            "Imported {}: {} added, {} updated, {} removed, {} kept",
            self.collection, self.added, self.updated, self.removed, self.kept
        )
    }
}

pub fn imported(json: &str) -> Result<LinkImported, String> {
    serde_json::from_str(json).map_err(|e| format!("http import: {e}"))
}

/// How an import from a link authenticates.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LinkAuth {
    None,
    /// `--preset <PREFIX>`.
    Preset(String),
    /// `--token -`, the token on stdin.
    Token,
}

/// `http import <url> [--preset P | --token -] [--profile p] --json`:
/// the URL its own argument, the token never.
pub fn import_args(url: &str, auth: &LinkAuth, profile: &[String]) -> Vec<String> {
    let mut a: Vec<String> = vec!["http".into(), "import".into(), url.into()];
    match auth {
        LinkAuth::None => {}
        LinkAuth::Preset(p) => a.extend(["--preset".to_string(), p.clone()]),
        LinkAuth::Token => a.extend(["--token".to_string(), "-".to_string()]),
    }
    a.extend(profile.iter().cloned());
    a.push("--json".into());
    a
}

/// A link Kludge can be handed: `http://` or `https://`, one line, no
/// spaces (so it can never be read as a flag).
pub fn is_link(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    (low.starts_with("http://") || low.starts_with("https://"))
        && url.len() > "http://".len()
        && !url.chars().any(char::is_whitespace)
}

/// How an import from a link ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Imported(LinkImported),
    /// Exit 3: the link wants a token (Kludge's line).
    Auth(String),
    Failed(String),
}

/// Run the import: logged as verb, exit code and time (and the first
/// line of a failure), never the token, which is stdin only.
pub fn import_call(r: &dyn Runner, args: &[String], token: Option<&[u8]>) -> Outcome {
    let t = Instant::now();
    let (code, res) = r.run_in(args, token, IMPORT_TIMEOUT, None);
    let ms = t.elapsed().as_millis();
    let verb = verb_of(args);
    match (&res, code) {
        (Err(Failure::Exit(err)), Some(c)) => {
            say!("kludge: {verb} exit {c} in {ms} ms: {}", log_line(err))
        }
        (Err(Failure::Spawn(e)), _) => say!("kludge: {verb} did not start ({ms} ms): {e}"),
        (_, Some(c)) => say!("kludge: {verb} exit {c} in {ms} ms"),
        (_, None) => say!("kludge: {verb} did not finish ({ms} ms)"),
    }
    match res {
        Ok(o) => match imported(&o.text) {
            Ok(i) => Outcome::Imported(i),
            Err(e) => {
                say!("kludge: {verb}: couldn't read its answer");
                Outcome::Failed(e)
            }
        },
        Err(Failure::Exit(err)) if code == Some(AUTH_EXIT) => Outcome::Auth(first_line(&err)),
        Err(Failure::Exit(err)) if cli::needs_newer(&err) => Outcome::Failed(LINK_OLDER.into()),
        Err(Failure::Exit(err)) => Outcome::Failed(first_line(&cli::error_text(&err))),
        Err(Failure::TimedOut) => Outcome::Failed(format!(
            "kludge {verb} did not answer in {} s",
            IMPORT_TIMEOUT.as_secs()
        )),
        Err(Failure::Cancelled) => Outcome::Failed("cancelled".into()),
        Err(Failure::Spawn(e)) => Outcome::Failed(format!("kludge: {e}")),
    }
}

fn first_line(s: &str) -> String {
    let clean = parse::strip_ansi(s);
    clean
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed")
        .to_string()
}

/// `http presets --json` as choices, and the line Kludge says when the
/// profile has none; or why it could not be listed.
pub type Choices = Result<(Vec<PresetChoice>, Option<String>), String>;

/// A token preset as the link's level and Auth row offer it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetChoice {
    /// What `--preset` and `{"auth": {"preset": …}}` take.
    pub prefix: String,
    pub name: String,
    /// `cached, 12m left` or `fetches a token`.
    pub words: String,
    /// Why it cannot be used (it does not resolve): Kludge's stderr line.
    /// Such a preset is shown dim and never picked.
    pub unusable: Option<String>,
}

/// `cached, 12m left` (a token still good) or `fetches a token`.
pub fn cached_words(expires_at: i64, now: i64) -> String {
    let left = expires_at - now;
    if expires_at <= 0 || left <= 0 {
        return "fetches a token".into();
    }
    let m = left / 60;
    if m >= 60 {
        format!("cached, {}h {}m left", m / 60, m % 60)
    } else {
        format!("cached, {m}m left")
    }
}

/// The presets of `http presets --json` (its stdout) and why some do not
/// resolve (its stderr, `http presets: preset JWT: set JWT_OAUTH_CLIENT_ID
/// in the HTTP profile`), and the line it says when the profile has none.
pub fn preset_choices(
    json: &str,
    stderr: &str,
    now: i64,
) -> Result<(Vec<PresetChoice>, Option<String>), String> {
    let list = parse::presets(json)?;
    let mut why: HashMap<String, String> = HashMap::new();
    let mut none = None;
    for l in parse::strip_ansi(stderr).lines().map(str::trim) {
        let Some(rest) = l.strip_prefix("http presets: ") else {
            continue;
        };
        if let Some(p) = rest.strip_prefix("preset ")
            && let Some((prefix, reason)) = p.split_once(": ")
        {
            why.insert(prefix.to_string(), reason.to_string());
        } else if rest.contains("defines no token preset") {
            none = Some(rest.to_string());
        }
    }
    let choices = list
        .into_iter()
        .map(|p| {
            let unusable = (p.grant.is_empty() || p.host.is_empty()).then(|| {
                why.get(&p.prefix)
                    .cloned()
                    .unwrap_or_else(|| "it does not resolve in this profile".into())
            });
            PresetChoice {
                words: cached_words(p.expires_at, now),
                name: if p.name.is_empty() {
                    p.prefix.clone()
                } else {
                    p.name.clone()
                },
                prefix: p.prefix,
                unusable,
            }
        })
        .collect();
    Ok((choices, none))
}

/// `http presets --json` on `r` (for `profile`): the choices, or why not.
pub fn presets_call(r: &dyn Runner, profile: &[String]) -> Choices {
    let mut args: Vec<String> = ["http", "presets", "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.extend(profile.iter().cloned());
    let o = call(r, &args, LIST_TIMEOUT, None)?;
    cli::read(&TOOL, &args, preset_choices(&o.text, &o.stderr, now_secs()))
}

/// What a clip that looks like a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Jwt,
    /// 20 or more characters, no spaces, a token's alphabet.
    Opaque,
}

/// The token in `text` when it looks like one: a JWT (`eyJ….….…`), or
/// 20 or more characters with no spaces of a token's alphabet (letters
/// and digits both; no `.`, `:` or leading `/`, so a host, a URL or a
/// path is not one). `Bearer ` before it is dropped. Ordinary text is
/// not.
pub fn token_like(text: &str) -> Option<(&str, TokenKind)> {
    let t = text.trim();
    let t = match t.get(..7) {
        Some(b) if b.eq_ignore_ascii_case("bearer ") => t[7..].trim(),
        _ => t,
    };
    if t.is_empty() || t.len() > 16 * 1024 || t.chars().any(char::is_whitespace) {
        return None;
    }
    let b64 = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '='))
    };
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() == 3 && t.starts_with("eyJ") && parts.iter().all(|p| b64(p)) {
        return Some((t, TokenKind::Jwt));
    }
    let alphabet = t
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '~' | '+' | '/' | '='));
    let mixed = t.chars().any(|c| c.is_ascii_digit()) && t.chars().any(|c| c.is_ascii_alphabetic());
    (t.len() >= 20 && alphabet && mixed && !t.starts_with('/')).then_some((t, TokenKind::Opaque))
}

/// The newest clip that looks like a token (the panel keeps it current
/// from the clipboard history): what a token field starts with.
#[derive(Clone)]
pub struct ClipToken {
    pub value: Zeroizing<String>,
    pub kind: TokenKind,
    pub at: SystemTime,
}

impl std::fmt::Debug for ClipToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClipToken({:?}, ********)", self.kind)
    }
}

impl ClipToken {
    /// `a JWT copied 3 min ago` (never any of it).
    pub fn words(&self, now: SystemTime) -> String {
        let what = match self.kind {
            TokenKind::Jwt => "a JWT",
            TokenKind::Opaque => "a token",
        };
        let mins = now.duration_since(self.at).map_or(0, |d| d.as_secs() / 60);
        match mins {
            0 => format!("{what} copied just now"),
            m if m < 120 => format!("{what} copied {m} min ago"),
            m => format!("{what} copied {} h ago", m / 60),
        }
    }
}

/// Where an import from a link is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Importing,
    /// Exit 3: Kludge's line; the presets once listed.
    NeedsAuth {
        said: String,
        presets: Option<Choices>,
    },
    Done(LinkImported),
    Failed(String),
}

/// The link imported last (or being imported) and how it went.
#[derive(Clone, Debug)]
pub struct LinkState {
    pub url: String,
    pub step: Step,
    /// Which import this is (a late answer of an earlier one is dropped).
    pub seq: u64,
}

/// A token being pasted for `url` (the panel's value field, a password).
pub struct TokenEdit {
    pub url: String,
    /// What the field starts with (the clip), taken once.
    pub prefill: Option<Zeroizing<String>>,
    /// The clip is in the field (its words for the hint).
    pub from_clip: Option<String>,
}

impl KludgeSource {
    /// The newest token-like clip (None: there is none).
    pub fn set_clipboard_token(&mut self, t: Option<ClipToken>) {
        self.clip_token = t;
    }

    /// Whether this Kludge imports from a link: Some(false) older, None
    /// not known yet.
    pub(in crate::sources) fn link_ok(&self) -> Option<bool> {
        self.version.map(|v| v >= LINK)
    }

    /// The node of `item` (one per link and choice, made as they come).
    fn link_node(&mut self, item: Item, text: &str, hint: &str) -> usize {
        if let Some(&n) = self.link_nodes.get(&item) {
            self.nodes[n].text = text.to_string();
            self.nodes[n].hint = hint.to_string();
            return n;
        }
        let n = self.insert(Built::leaf(text, hint, item.clone()));
        self.link_nodes.insert(item, n);
        n
    }

    /// The level's rows for what is typed, made each frame it shows (no
    /// import: that runs on Enter only). After a 401 or 403, the presets
    /// are listed once.
    pub(in crate::sources) fn drive_link(&mut self, q: &str, wake: &Waker) {
        if q.is_empty() || self.link_ok() != Some(true) {
            return;
        }
        let state = self.link.clone().filter(|l| l.url == q);
        if let Some(LinkState {
            step: Step::NeedsAuth { presets: None, .. },
            seq,
            ..
        }) = &state
            && self.link_presets_asked != *seq
        {
            let seq = *seq;
            self.link_presets_asked = seq;
            let profile = self.pflag();
            self.spawn(Target::LinkPresets(seq), wake, move |r| {
                Payload::Choices(presets_call(r, &profile))
            });
        }
        match state.map(|l| l.step) {
            Some(Step::Done(imp)) => {
                self.link_node(
                    Item::LinkDone {
                        collection: imp.collection.clone(),
                    },
                    &imp.line(),
                    "Enter opens the collection",
                );
            }
            Some(Step::NeedsAuth { presets, .. }) => {
                if let Some(Ok((list, _))) = presets {
                    for p in list.iter().filter(|p| p.unusable.is_none()) {
                        self.link_node(
                            Item::LinkPreset {
                                url: q.to_string(),
                                prefix: p.prefix.clone(),
                            },
                            &p.name,
                            &p.words,
                        );
                    }
                }
                let hint = match &self.clip_token {
                    Some(c) => format!(
                        "hidden, sent on stdin, never saved; {} is in it",
                        c.words(SystemTime::now())
                    ),
                    None => "hidden, sent on stdin, never saved".into(),
                };
                self.link_node(
                    Item::LinkPaste { url: q.to_string() },
                    "Paste a token",
                    &hint,
                );
            }
            Some(Step::Importing) => {}
            Some(Step::Failed(e)) => {
                self.link_node(
                    Item::LinkUrl { url: q.to_string() },
                    &format!("Import {q}"),
                    &e,
                );
            }
            None => {
                let hint = if is_link(q) {
                    format!("Enter imports it: kludge http import {q} --json")
                } else {
                    "a link starts with http:// or https://".into()
                };
                self.link_node(
                    Item::LinkUrl { url: q.to_string() },
                    &format!("Import {q}"),
                    &hint,
                );
            }
        }
    }

    /// The level's rows: the prompt, the import, then (a 401 or 403) the
    /// presets and Paste a token, or what it imported.
    pub(in crate::sources) fn link_rows(&self, q: &str) -> Vec<Row> {
        match self.link_ok() {
            Some(false) => return vec![self.info(LINK_OLDER, INFO_ID)],
            None => return vec![self.info("asking Kludge what it is…", INFO_ID)],
            Some(true) => {}
        }
        if q.is_empty() {
            return vec![self.info(PROMPT, INFO_ID)];
        }
        let node = |item: Item| self.link_nodes.get(&item).copied();
        let row = |n: usize| self.row(n, None, String::new());
        let state = self.link.as_ref().filter(|l| l.url == q);
        let mut out = Vec::new();
        match state.map(|l| &l.step) {
            Some(Step::Importing) => out.push(self.info(&format!("importing {q}…"), INFO_ID)),
            Some(Step::Done(imp)) => {
                if let Some(n) = node(Item::LinkDone {
                    collection: imp.collection.clone(),
                }) {
                    out.push(row(n));
                }
            }
            Some(Step::NeedsAuth { said, presets }) => {
                out.push(self.info(&format!("{said} · pick a token for it"), INFO_ID));
                match presets {
                    None => out.push(self.info("listing the token presets…", INFO_ID)),
                    Some(Err(e)) => out.push(self.info(e, INFO_ID)),
                    Some(Ok((list, none))) if list.is_empty() => out.push(
                        self.info(
                            none.as_deref()
                                .unwrap_or("this profile has no token presets"),
                            INFO_ID,
                        ),
                    ),
                    Some(Ok((list, _))) => {
                        for p in list {
                            match &p.unusable {
                                Some(why) => {
                                    out.push(self.info(&format!("{}: {why}", p.name), INFO_ID))
                                }
                                None => {
                                    if let Some(n) = node(Item::LinkPreset {
                                        url: q.to_string(),
                                        prefix: p.prefix.clone(),
                                    }) {
                                        out.push(row(n));
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(n) = node(Item::LinkPaste { url: q.to_string() }) {
                    out.push(row(n));
                }
            }
            Some(Step::Failed(_)) | None => {
                if let Some(n) = node(Item::LinkUrl { url: q.to_string() }) {
                    out.push(row(n));
                }
            }
        }
        if out.is_empty() {
            out.push(self.info(PROMPT, INFO_ID));
        }
        out
    }

    /// Enter on an import row (the link, or a preset after a 401): the
    /// import on a thread. The footer line.
    pub fn import_link(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let (url, auth) = match self.nodes.get(n).map(|x| x.item.clone())? {
            Item::LinkUrl { url } => (url, LinkAuth::None),
            Item::LinkPreset { url, prefix } => (url, LinkAuth::Preset(prefix)),
            _ => return None,
        };
        if !is_link(&url) {
            return Some("a link starts with http:// or https://".into());
        }
        self.start_link(url, auth, None, wake)
    }

    /// `import_call` on a thread for `url` (`token`: on stdin).
    fn start_link(
        &mut self,
        url: String,
        auth: LinkAuth,
        token: Option<Zeroizing<String>>,
        wake: &Waker,
    ) -> Option<String> {
        if self.link_ok() != Some(true) {
            return Some(LINK_OLDER.into());
        }
        if self
            .link
            .as_ref()
            .is_some_and(|l| l.step == Step::Importing)
        {
            return Some("an import from a link is on its way".into());
        }
        self.link_seq += 1;
        let seq = self.link_seq;
        self.link = Some(LinkState {
            url: url.clone(),
            step: Step::Importing,
            seq,
        });
        let args = import_args(&url, &auth, &self.pflag());
        let said = match &auth {
            LinkAuth::None => format!("importing {url}…"),
            LinkAuth::Preset(p) => format!("importing {url} with preset {p}…"),
            LinkAuth::Token => format!("importing {url} with the token pasted…"),
        };
        self.spawn(Target::Link(seq), wake, move |r| {
            let input = token.as_ref().map(|t| t.as_bytes());
            Payload::LinkDone(import_call(r, &args, input))
        });
        Some(said)
    }

    /// Enter on Paste a token: the panel's value field, a password, with
    /// the token-like clip copied last in it (`KeyEditor`).
    pub fn begin_link_token(&mut self, n: usize) -> Option<String> {
        let Item::LinkPaste { url } = self.nodes.get(n).map(|x| x.item.clone())? else {
            return None;
        };
        let now = SystemTime::now();
        self.edit = None;
        self.link_query = None;
        self.link_token = Some(TokenEdit {
            url,
            prefill: Some(
                self.clip_token
                    .as_ref()
                    .map_or_else(|| Zeroizing::new(String::new()), |c| c.value.clone()),
            ),
            from_clip: self.clip_token.as_ref().map(|c| c.words(now)),
        });
        None
    }

    /// The token field's Enter: the import with `--token -`, the token
    /// on stdin. The footer line.
    pub(in crate::sources) fn save_link_token(&mut self, value: &str, wake: &Waker) -> String {
        let Some(e) = self.link_token.take() else {
            return String::new();
        };
        let t = value.trim();
        if t.is_empty() {
            return "no token: nothing sent".into();
        }
        if t.contains(KLUDGE_MASK) {
            return MASKED_TOKEN.into();
        }
        let token = Zeroizing::new(t.to_string());
        self.start_link(e.url, LinkAuth::Token, Some(token), wake)
            .unwrap_or_default()
    }

    /// What the import's thread said (`Target::Link(seq)`).
    pub(in crate::sources) fn link_done(&mut self, seq: u64, out: Outcome) {
        let Some(l) = self.link.as_mut().filter(|l| l.seq == seq) else {
            return;
        };
        match out {
            Outcome::Imported(imp) => {
                self.status.push(imp.line());
                l.step = Step::Done(imp);
                self.reload_http();
            }
            Outcome::Auth(said) => {
                self.status
                    .push(format!("{said}: pick a token preset, or paste a token"));
                // Listed by the level (`drive_link`), which has a waker.
                l.step = Step::NeedsAuth {
                    said,
                    presets: None,
                };
            }
            Outcome::Failed(e) => {
                self.status.push(e.clone());
                l.step = Step::Failed(e);
            }
        }
    }

    /// The presets listed for the 401 of import `seq`.
    pub(in crate::sources) fn link_presets(&mut self, seq: u64, got: Choices) {
        if let Some(LinkState {
            step: Step::NeedsAuth { presets, .. },
            ..
        }) = self.link.as_mut().filter(|l| l.seq == seq)
        {
            *presets = Some(got);
        }
    }

    /// The token field's hint while one is pasted.
    pub(in crate::sources) fn link_token_hint(&self) -> Option<String> {
        let e = self.link_token.as_ref()?;
        Some(match &e.from_clip {
            Some(w) => format!(
                "Token for {} ({w} is in it, hidden): Enter imports, sent on stdin, never saved",
                e.url
            ),
            None => format!(
                "Paste the token for {} (hidden): Enter imports, sent on stdin, never saved",
                e.url
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMPORT: &str = include_str!("../testdata/kludge-7.7-spec-http-import.json");
    const PRESETS: &str = include_str!("../testdata/kludge-7.7-spec-http-presets.json");

    #[test]
    fn the_import_reads_as_one_line_and_the_url_is_its_own_argument() {
        let i = imported(IMPORT).unwrap();
        assert_eq!(
            i.line(),
            "Imported Orders API: 12 added, 3 updated, 1 removed, 4 kept"
        );
        let url = "http://localhost:8000/docs";
        assert_eq!(
            import_args(url, &LinkAuth::None, &[]),
            ["http", "import", url, "--json"]
        );
        assert_eq!(
            import_args(
                url,
                &LinkAuth::Preset("QA".into()),
                &["--profile".into(), "dev".into()]
            ),
            [
                "http",
                "import",
                url,
                "--preset",
                "QA",
                "--profile",
                "dev",
                "--json"
            ]
        );
        assert_eq!(
            import_args(url, &LinkAuth::Token, &[]),
            ["http", "import", url, "--token", "-", "--json"]
        );
        assert!(is_link(url) && is_link("HTTPS://h/x"));
        for not in [
            "localhost:8000/docs",
            "-x",
            "http://",
            "http://a b",
            "ftp://h",
        ] {
            assert!(!is_link(not), "{not}");
        }
    }

    #[test]
    fn presets_say_cached_or_fetch_and_an_unusable_one_says_why() {
        let stderr = "http presets: preset JWT: set JWT_OAUTH_CLIENT_ID in the HTTP profile\n";
        let (list, none) = preset_choices(PRESETS, stderr, 1_762_900_000 - 12 * 60).unwrap();
        assert_eq!(none, None);
        let words: Vec<(&str, &str, Option<&str>)> = list
            .iter()
            .map(|p| (p.name.as_str(), p.words.as_str(), p.unusable.as_deref()))
            .collect();
        assert_eq!(
            words,
            [
                ("Qa", "cached, 12m left", None),
                ("Okta dev", "fetches a token", None),
                (
                    "JWT",
                    "fetches a token",
                    Some("set JWT_OAUTH_CLIENT_ID in the HTTP profile")
                ),
            ]
        );
        assert_eq!(
            cached_words(1000 + 3 * 3600 + 5 * 60, 1000),
            "cached, 3h 5m left"
        );
        let (list, none) = preset_choices(
            "[]",
            "http presets: profile dev defines no token preset (add <PREFIX>_OAUTH_CLIENT_ID)\n",
            0,
        )
        .unwrap();
        assert!(list.is_empty());
        assert_eq!(
            none.as_deref(),
            Some("profile dev defines no token preset (add <PREFIX>_OAUTH_CLIENT_ID)")
        );
    }

    #[test]
    fn a_jwt_or_a_long_token_is_token_like_and_ordinary_text_is_not() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmYWtlIn0.c2lnbmF0dXJlLWZha2U";
        assert_eq!(token_like(jwt), Some((jwt, TokenKind::Jwt)));
        assert_eq!(
            token_like(&format!("Bearer {jwt}\n")),
            Some((jwt, TokenKind::Jwt))
        );
        let opaque = "fake_tok_8f3a9c2e1b7d4f60a5c3";
        assert_eq!(token_like(opaque), Some((opaque, TokenKind::Opaque)));
        for not in [
            "hello world, this is an ordinary sentence",
            "short1",
            "https://example.com/a/very/long/path/12345",
            "/usr/local/bin/something123456",
            "api.example.com.internal42",
            "abcdefghijklmnopqrstuvwxyz",
            "12345678901234567890123",
            "",
        ] {
            assert_eq!(token_like(not), None, "{not}");
        }
        let c = ClipToken {
            value: Zeroizing::new(jwt.to_string()),
            kind: TokenKind::Jwt,
            at: SystemTime::now() - Duration::from_secs(180),
        };
        assert_eq!(c.words(SystemTime::now()), "a JWT copied 3 min ago");
        assert!(!format!("{c:?}").contains("eyJ"), "never in a debug print");
    }
}
