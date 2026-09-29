//! Environment profiles in the database.
//!
//! A profile is a named, ordered set of `KEY=value` pairs (connection
//! strings, base URLs, tokens) plus the HTTP tab's cookie jar for it.
//! One row per profile in [`ENV_PROFILES_TABLE`] (key = the name, value
//! = the [`EnvProfile`] as JSON). Every save whose vars changed pushes
//! the replaced profile to [`ENV_HISTORY_TABLE`] as `<name>/<unix_ms>`;
//! the newest [`ENV_HISTORY_KEEP`] per profile are kept. [`ENV_META_TABLE`]
//! holds the last-saved time per profile and the HTTP-migration marker.
//!
//! The HTTP and Settings tabs share this through `kludge-storage`, so
//! neither depends on the other. Which profile is *active* is not stored
//! here: it is per session (the app shell's `env_active`).
//!
//! `.env` text is parsed and written by the pure [`parse_dotenv`] /
//! [`to_dotenv`]; [`is_secret_key`] is the "looks like a secret" rule.
//! Secrets are plain rows (like the HTTP tab's auth fields) - no
//! encryption at rest.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::traits::{KvHandle, StorageResult};

/// One row per profile: key = name, value = [`EnvProfile`] JSON.
pub const ENV_PROFILES_TABLE: &str = "env/profiles";
/// Previous versions: key = `<name>/<unix_ms>`, value = the replaced profile.
pub const ENV_HISTORY_TABLE: &str = "env/history";
/// `saved/<name>` = last save (unix ms); `http_migrated` = the marker.
pub const ENV_META_TABLE: &str = "env/meta";
/// History entries kept per profile.
pub const ENV_HISTORY_KEEP: usize = 20;
/// The profiles an empty table is seeded with, in display order.
pub const DEFAULT_PROFILES: [&str; 5] = ["local", "dev", "qa", "prod", "sandbox"];
/// A profile whose vars back every other profile's (`{{KEY}}` falls
/// back to it when the active profile has no such key).
pub const SHARED_PROFILE: &str = "shared";
/// How a secret value is drawn.
pub const MASK: &str = "********";

/// The HTTP tab's own environments from before the env store, migrated once.
const HTTP_ENVS_TABLE: &str = "http/envs";
const META_HTTP_MIGRATED: &str = "http_migrated";
const META_SAVED_PREFIX: &str = "saved/";

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Bumped by every profile write in this process. Tabs that cache a
/// profile compare it on `poll` and re-read when it moved - a write from
/// another session (or a CLI import through the server) then reaches
/// them without a message.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn bump() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One variable of a profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub key: String,
    #[serde(default)]
    pub value: String,
    /// Drawn as [`MASK`] until revealed.
    #[serde(default)]
    pub secret: bool,
}

impl EnvVar {
    /// A var, secret when its key looks like one ([`is_secret_key`]).
    pub fn new(key: &str, value: &str) -> Self {
        Self {
            key: key.to_string(),
            value: value.to_string(),
            secret: is_secret_key(key),
        }
    }
}

/// A named set of vars (order preserved) and its cookie jar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvProfile {
    pub name: String,
    #[serde(default)]
    pub vars: Vec<EnvVar>,
    /// The HTTP tab's cookies for this profile, opaque here.
    #[serde(default)]
    pub cookies: Vec<serde_json::Value>,
}

/// What [`EnvProfile::set`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetOutcome {
    Added,
    Replaced,
    Unchanged,
}

/// Counts for a merge of pairs into a profile (paste, import, copy).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeCounts {
    pub added: usize,
    pub replaced: usize,
    pub unchanged: usize,
}

/// Counts for replacing a profile's vars with a whole `.env` text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RawCounts {
    pub added: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub removed: usize,
}

impl EnvProfile {
    /// An empty profile.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..Self::default()
        }
    }

    /// The var called `key`.
    pub fn get(&self, key: &str) -> Option<&EnvVar> {
        self.vars.iter().find(|v| v.key == key)
    }

    /// Set `key` to `value`: in place when it exists (its secret flag
    /// kept), else appended, secret by [`is_secret_key`].
    pub fn set(&mut self, key: &str, value: &str) -> SetOutcome {
        match self.vars.iter_mut().find(|v| v.key == key) {
            Some(v) if v.value == value => SetOutcome::Unchanged,
            Some(v) => {
                v.value = value.to_string();
                SetOutcome::Replaced
            }
            None => {
                self.vars.push(EnvVar::new(key, value));
                SetOutcome::Added
            }
        }
    }

    /// [`EnvProfile::set`] every pair, counting what happened.
    pub fn merge_pairs(&mut self, pairs: &[(String, String)]) -> MergeCounts {
        let mut c = MergeCounts::default();
        for (k, v) in pairs {
            match self.set(k, v) {
                SetOutcome::Added => c.added += 1,
                SetOutcome::Replaced => c.replaced += 1,
                SetOutcome::Unchanged => c.unchanged += 1,
            }
        }
        c
    }

    /// Merge whole vars (a copy from another profile): values as
    /// [`EnvProfile::merge_pairs`], and a copied secret stays secret.
    pub fn merge_vars(&mut self, vars: &[EnvVar]) -> MergeCounts {
        let mut c = MergeCounts::default();
        for v in vars {
            match self.set(&v.key, &v.value) {
                SetOutcome::Added => c.added += 1,
                SetOutcome::Replaced => c.replaced += 1,
                SetOutcome::Unchanged => c.unchanged += 1,
            }
            if v.secret
                && let Some(mine) = self.vars.iter_mut().find(|m| m.key == v.key)
            {
                mine.secret = true;
            }
        }
        c
    }

    /// Remove `key`; `true` when it was there.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.vars.len();
        self.vars.retain(|v| v.key != key);
        self.vars.len() != before
    }

    /// `key -> value` for substitution.
    pub fn vars_map(&self) -> BTreeMap<String, String> {
        self.vars
            .iter()
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect()
    }

    /// The profile as `.env` text with every secret not in `revealed`
    /// written as [`MASK`], plus the keys that were masked (what
    /// [`EnvProfile::replace_from_pairs`] needs back).
    pub fn masked_dotenv(&self, revealed: &HashSet<String>) -> (String, HashSet<String>) {
        let mut masked = HashSet::new();
        let shown: Vec<EnvVar> = self
            .vars
            .iter()
            .map(|v| {
                if v.secret && !revealed.contains(&v.key) {
                    masked.insert(v.key.clone());
                    EnvVar {
                        value: MASK.to_string(),
                        ..v.clone()
                    }
                } else {
                    v.clone()
                }
            })
            .collect();
        (to_dotenv(&shown), masked)
    }

    /// Replace the vars with `pairs` (a whole `.env` text, in its order).
    /// A pair whose key is in `masked` and whose value is still exactly
    /// [`MASK`] keeps the stored value; an existing key keeps its secret
    /// flag, a new one gets [`is_secret_key`]. Keys not in `pairs` go.
    pub fn replace_from_pairs(
        &mut self,
        pairs: &[(String, String)],
        masked: &HashSet<String>,
    ) -> RawCounts {
        let mut c = RawCounts::default();
        let mut next = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            match self.get(k) {
                Some(old) => {
                    let value = if v == MASK && masked.contains(k) {
                        old.value.clone()
                    } else {
                        v.clone()
                    };
                    if value == old.value {
                        c.unchanged += 1;
                    } else {
                        c.changed += 1;
                    }
                    next.push(EnvVar {
                        key: k.clone(),
                        value,
                        secret: old.secret,
                    });
                }
                None => {
                    c.added += 1;
                    next.push(EnvVar::new(k, v));
                }
            }
        }
        let keep: HashSet<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
        c.removed = self
            .vars
            .iter()
            .filter(|v| !keep.contains(v.key.as_str()))
            .count();
        self.vars = next;
        c
    }
}

/// True for a usable profile name: ASCII letters, digits, `-`, `_`, `.`;
/// 1..=64 characters.
pub fn is_valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// True for a usable `.env` key: a letter or `_`, then letters, digits,
/// `_`, `.`, `-`.
pub fn is_valid_key(key: &str) -> bool {
    let mut cs = key.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The "looks like a secret" rule for keys that arrive without a flag
/// (import, paste, new vars):
/// `(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)`.
pub fn is_secret_key(key: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)",
        )
        .expect("secret-key regex")
    })
    .is_match(key)
}

/// A line of `.env` text that didn't parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DotenvError {
    /// 1-based.
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for DotenvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Parsed `.env` text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dotenv {
    /// In text order; a key given twice appears once, where it first
    /// appeared, with its last value.
    pub pairs: Vec<(String, String)>,
    pub errors: Vec<DotenvError>,
}

impl Dotenv {
    /// The errors as one status-line string (`line 3: ...; line 7: ...`).
    pub fn error_summary(&self) -> String {
        self.errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Parse `.env` text: `KEY=value`, `export KEY=value`, `"double"` (with
/// `\n \t \r \" \\ \$` escapes) and `'single'` (literal) quotes, `#`
/// comments (whole-line, or after whitespace in an unquoted value) and
/// blank lines. Bad lines are reported with their number.
pub fn parse_dotenv(text: &str) -> Dotenv {
    let mut out = Dotenv::default();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_start();
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export")
            .filter(|r| r.starts_with([' ', '\t']))
            .map(str::trim_start)
            .unwrap_or(line);
        let err = |message: String| DotenvError {
            line: i + 1,
            message,
        };
        let Some((k, v)) = line.split_once('=') else {
            out.errors.push(err(format!(
                "expected KEY=value, got `{}`",
                clip(line.trim())
            )));
            continue;
        };
        let key = k.trim();
        if !is_valid_key(key) {
            out.errors.push(err(format!("bad key `{}`", clip(key))));
            continue;
        }
        match parse_value(v) {
            Ok(value) => match out.pairs.iter_mut().find(|(k, _)| k == key) {
                Some(p) => p.1 = value,
                None => out.pairs.push((key.to_string(), value)),
            },
            Err(m) => out.errors.push(err(m)),
        }
    }
    out
}

fn clip(s: &str) -> String {
    if s.chars().count() <= 40 {
        s.to_string()
    } else {
        s.chars().take(37).collect::<String>() + "..."
    }
}

fn parse_value(raw: &str) -> Result<String, String> {
    let s = raw.trim_start();
    if let Some(rest) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        loop {
            match chars.next() {
                None => return Err("unterminated \" quote".into()),
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(c @ ('"' | '\\' | '$')) => out.push(c),
                    Some(c) => {
                        out.push('\\');
                        out.push(c);
                    }
                    None => return Err("unterminated \" quote".into()),
                },
                Some(c) => out.push(c),
            }
        }
        after_quote(chars.as_str())?;
        return Ok(out);
    }
    if let Some(rest) = s.strip_prefix('\'') {
        return match rest.find('\'') {
            Some(end) => {
                after_quote(&rest[end + 1..])?;
                Ok(rest[..end].to_string())
            }
            None => Err("unterminated ' quote".into()),
        };
    }
    // Unquoted: a `#` after whitespace starts a comment.
    let mut end = raw.len();
    let mut prev_ws = false;
    for (i, c) in raw.char_indices() {
        if c == '#' && prev_ws {
            end = i;
            break;
        }
        prev_ws = c.is_whitespace();
    }
    Ok(raw[..end].trim().to_string())
}

fn after_quote(rest: &str) -> Result<(), String> {
    let t = rest.trim();
    if t.is_empty() || t.starts_with('#') {
        Ok(())
    } else {
        Err(format!("unexpected `{}` after the closing quote", clip(t)))
    }
}

fn needs_quotes(v: &str) -> bool {
    v.starts_with(char::is_whitespace)
        || v.ends_with(char::is_whitespace)
        || v.starts_with(['"', '\''])
        || v.contains(['#', '"', '\\', '\n', '\r', '\t'])
}

/// One `.env` line for `key` / `value`, double-quoted (with escapes)
/// only when the value needs it.
pub fn dotenv_line(key: &str, value: &str) -> String {
    if !needs_quotes(value) {
        return format!("{key}={value}");
    }
    let mut q = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '\\' => q.push_str("\\\\"),
            '"' => q.push_str("\\\""),
            '\n' => q.push_str("\\n"),
            '\r' => q.push_str("\\r"),
            '\t' => q.push_str("\\t"),
            c => q.push(c),
        }
    }
    format!("{key}=\"{q}\"")
}

/// `vars` as `.env` text, one [`dotenv_line`] each, real values.
/// [`parse_dotenv`] reads it back to the same pairs.
pub fn to_dotenv(vars: &[EnvVar]) -> String {
    vars.iter()
        .map(|v| dotenv_line(&v.key, &v.value) + "\n")
        .collect()
}

/// One saved-over version of a profile.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvHistoryEntry {
    /// The history row key (`<name>/<unix_ms>`) - pass to
    /// [`EnvStore::restore`].
    pub id: String,
    pub saved_ms: u64,
    pub profile: EnvProfile,
}

/// What [`EnvStore::migrate_http_envs`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Already migrated earlier: nothing ran.
    pub skipped: bool,
    /// HTTP envs merged into a profile of the same name.
    pub merged: Vec<String>,
    /// HTTP envs that became new profiles.
    pub added: Vec<String>,
    /// `(profile, key)` where the profile had another value; the HTTP
    /// value won.
    pub conflicts: Vec<(String, String)>,
    /// `(env, key)` of disabled HTTP vars, which were not migrated (the
    /// old row still has them).
    pub disabled: Vec<(String, String)>,
    pub errors: Vec<String>,
}

impl MigrationReport {
    /// One log line per event.
    pub fn log_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for n in &self.merged {
            out.push(format!("env: merged HTTP env `{n}` into profile `{n}`"));
        }
        for n in &self.added {
            out.push(format!("env: HTTP env `{n}` became profile `{n}`"));
        }
        for (p, k) in &self.conflicts {
            out.push(format!(
                "env: conflict in `{p}`: `{k}` had another value; the HTTP env's value won"
            ));
        }
        for (e, k) in &self.disabled {
            out.push(format!(
                "env: HTTP env `{e}`: disabled var `{k}` not migrated (still in http/envs)"
            ));
        }
        out.extend(self.errors.iter().map(|e| format!("env: migrate: {e}")));
        out
    }
}

/// The environment profiles over any [`KvHandle`].
#[derive(Clone)]
pub struct EnvStore {
    kv: KvHandle,
}

fn check_name(name: &str) -> StorageResult<()> {
    if is_valid_profile_name(name) {
        Ok(())
    } else {
        Err(format!(
            "bad profile name `{name}` (letters, digits, - _ . only)"
        ))
    }
}

fn decode(name: &str, bytes: &[u8]) -> StorageResult<EnvProfile> {
    serde_json::from_slice(bytes).map_err(|e| format!("profile `{name}`: {e}"))
}

impl EnvStore {
    /// Wrap `kv`. Opens nothing; tables are created on first write.
    pub fn new(kv: KvHandle) -> Self {
        Self { kv }
    }

    /// Every profile: [`DEFAULT_PROFILES`] first (in that order), then
    /// the rest by name.
    pub fn load_all(&self) -> StorageResult<Vec<EnvProfile>> {
        let mut out = Vec::new();
        for (k, v) in self.kv.iter(ENV_PROFILES_TABLE, 0, usize::MAX)? {
            let name = String::from_utf8_lossy(&k).into_owned();
            out.push(decode(&name, &v)?);
        }
        let rank = |n: &str| {
            DEFAULT_PROFILES
                .iter()
                .position(|d| *d == n)
                .unwrap_or(DEFAULT_PROFILES.len())
        };
        out.sort_by(|a, b| rank(&a.name).cmp(&rank(&b.name)).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// The profile names, in [`EnvStore::load_all`] order.
    pub fn list(&self) -> StorageResult<Vec<String>> {
        Ok(self.load_all()?.into_iter().map(|p| p.name).collect())
    }

    /// The profile called `name`, `None` when there is none.
    pub fn load(&self, name: &str) -> StorageResult<Option<EnvProfile>> {
        check_name(name)?;
        match self.kv.get(ENV_PROFILES_TABLE, name.as_bytes())? {
            Some(b) => Ok(Some(decode(name, &b)?)),
            None => Ok(None),
        }
    }

    /// Save `p`. When its vars differ from the stored ones, the stored
    /// profile goes to history first (trimmed to [`ENV_HISTORY_KEEP`]).
    pub fn save(&self, p: &EnvProfile) -> StorageResult<()> {
        check_name(&p.name)?;
        let now = now_ms();
        if let Some(prev) = self.load(&p.name)?
            && prev.vars != p.vars
        {
            self.push_history(&prev, now)?;
        }
        self.write(p, now)
    }

    fn write(&self, p: &EnvProfile, now: u64) -> StorageResult<()> {
        let bytes = serde_json::to_vec(p).map_err(|e| e.to_string())?;
        self.kv.put(ENV_PROFILES_TABLE, p.name.as_bytes(), &bytes)?;
        self.kv.put(
            ENV_META_TABLE,
            format!("{META_SAVED_PREFIX}{}", p.name).as_bytes(),
            now.to_string().as_bytes(),
        )?;
        bump();
        Ok(())
    }

    /// Replace only the cookie jar of `name` (no history: cookies churn
    /// with every response). A missing profile is left missing.
    pub fn set_cookies(&self, name: &str, cookies: Vec<serde_json::Value>) -> StorageResult<()> {
        let Some(mut p) = self.load(name)? else {
            return Ok(());
        };
        if p.cookies == cookies {
            return Ok(());
        }
        p.cookies = cookies;
        self.write(&p, now_ms())
    }

    /// Remove profile `name`; it goes to history like a save.
    pub fn remove(&self, name: &str) -> StorageResult<()> {
        check_name(name)?;
        if let Some(prev) = self.load(name)? {
            self.push_history(&prev, now_ms())?;
        }
        self.kv.delete(ENV_PROFILES_TABLE, name.as_bytes())?;
        self.kv.delete(
            ENV_META_TABLE,
            format!("{META_SAVED_PREFIX}{name}").as_bytes(),
        )?;
        bump();
        Ok(())
    }

    fn push_history(&self, prev: &EnvProfile, now: u64) -> StorageResult<()> {
        let mut entries = self.history(&prev.name)?;
        // Strictly increasing keys, even within one millisecond.
        let ms = entries
            .iter()
            .map(|e| e.saved_ms + 1)
            .max()
            .map_or(now, |next| next.max(now));
        let id = format!("{}/{ms}", prev.name);
        let bytes = serde_json::to_vec(prev).map_err(|e| e.to_string())?;
        self.kv.put(ENV_HISTORY_TABLE, id.as_bytes(), &bytes)?;
        entries.insert(
            0,
            EnvHistoryEntry {
                id,
                saved_ms: ms,
                profile: EnvProfile::default(),
            },
        );
        entries.sort_by_key(|e| std::cmp::Reverse(e.saved_ms));
        for old in entries.iter().skip(ENV_HISTORY_KEEP) {
            self.kv.delete(ENV_HISTORY_TABLE, old.id.as_bytes())?;
        }
        Ok(())
    }

    /// Previous versions of `name`, newest first.
    pub fn history(&self, name: &str) -> StorageResult<Vec<EnvHistoryEntry>> {
        check_name(name)?;
        let prefix = format!("{name}/");
        let mut out = Vec::new();
        for (k, v) in self.kv.iter(ENV_HISTORY_TABLE, 0, usize::MAX)? {
            let Ok(key) = String::from_utf8(k) else {
                continue;
            };
            let Some(ms) = key
                .strip_prefix(&prefix)
                .and_then(|rest| rest.parse::<u64>().ok())
            else {
                continue;
            };
            let Ok(profile) = serde_json::from_slice::<EnvProfile>(&v) else {
                continue;
            };
            out.push(EnvHistoryEntry {
                id: key,
                saved_ms: ms,
                profile,
            });
        }
        out.sort_by_key(|e| std::cmp::Reverse(e.saved_ms));
        Ok(out)
    }

    /// Make history entry `id` the current vars of `name` (the cookie jar
    /// stays). A save, so the vars it replaces become a new entry.
    pub fn restore(&self, name: &str, id: &str) -> StorageResult<EnvProfile> {
        check_name(name)?;
        if !id.starts_with(&format!("{name}/")) {
            return Err(format!("history entry `{id}` does not belong to `{name}`"));
        }
        let bytes = self
            .kv
            .get(ENV_HISTORY_TABLE, id.as_bytes())?
            .ok_or_else(|| format!("no history entry `{id}`"))?;
        let old = decode(name, &bytes)?;
        let mut p = self.load(name)?.unwrap_or_else(|| EnvProfile::new(name));
        p.vars = old.vars;
        self.save(&p)?;
        Ok(p)
    }

    /// When `name` was last saved, unix ms.
    pub fn saved_ms(&self, name: &str) -> StorageResult<Option<u64>> {
        Ok(self
            .kv
            .get(
                ENV_META_TABLE,
                format!("{META_SAVED_PREFIX}{name}").as_bytes(),
            )?
            .and_then(|b| std::str::from_utf8(&b).ok()?.parse().ok()))
    }

    /// Create the empty [`DEFAULT_PROFILES`] when the table is empty.
    /// Returns the names created (none on every later call).
    pub fn seed_defaults(&self) -> StorageResult<Vec<String>> {
        if self.kv.len(ENV_PROFILES_TABLE)? > 0 {
            return Ok(Vec::new());
        }
        let mut made = Vec::new();
        for n in DEFAULT_PROFILES {
            self.save(&EnvProfile::new(n))?;
            made.push(n.to_string());
        }
        Ok(made)
    }

    /// One-time move of the HTTP tab's `http/envs` rows into profiles: a
    /// same-named profile gets the HTTP vars merged in (the HTTP value
    /// wins a conflict, reported), any other env becomes a new profile.
    /// Keys that look like secrets are flagged. The old rows stay where
    /// they are; `env/meta` `http_migrated` marks the move done.
    pub fn migrate_http_envs(&self) -> StorageResult<MigrationReport> {
        let mut r = MigrationReport::default();
        if self
            .kv
            .get(ENV_META_TABLE, META_HTTP_MIGRATED.as_bytes())?
            .is_some()
        {
            r.skipped = true;
            return Ok(r);
        }
        for (k, v) in self.kv.iter(HTTP_ENVS_TABLE, 0, usize::MAX)? {
            let row_key = String::from_utf8_lossy(&k).into_owned();
            let json: serde_json::Value = match serde_json::from_slice(&v) {
                Ok(j) => j,
                Err(e) => {
                    r.errors.push(format!("http/envs `{row_key}`: {e}"));
                    continue;
                }
            };
            let name = json
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or(&row_key)
                .to_string();
            if !is_valid_profile_name(&name) {
                r.errors
                    .push(format!("http env `{name}`: not a usable profile name"));
                continue;
            }
            let mut pairs: Vec<(String, String)> = Vec::new();
            match json.get("vars") {
                Some(serde_json::Value::Array(items)) => {
                    for it in items {
                        let key = it.get("key").and_then(|x| x.as_str()).unwrap_or("");
                        let val = it.get("value").and_then(|x| x.as_str()).unwrap_or("");
                        if key.is_empty() {
                            continue;
                        }
                        if it.get("enabled").and_then(|x| x.as_bool()) == Some(false) {
                            r.disabled.push((name.clone(), key.to_string()));
                            continue;
                        }
                        pairs.push((key.to_string(), val.to_string()));
                    }
                }
                // The oldest shape: `vars` as a map.
                Some(serde_json::Value::Object(map)) => {
                    for (key, val) in map {
                        pairs.push((key.clone(), val.as_str().unwrap_or_default().to_string()));
                    }
                }
                _ => {}
            }
            let cookies = json
                .get("cookies")
                .and_then(|c| c.as_array())
                .cloned()
                .unwrap_or_default();
            let existing = self.load(&name)?;
            let merged = existing.is_some();
            let mut p = existing.unwrap_or_else(|| EnvProfile::new(&name));
            for (key, val) in &pairs {
                if let Some(old) = p.get(key)
                    && old.value != *val
                {
                    r.conflicts.push((name.clone(), key.clone()));
                }
                p.set(key, val);
            }
            p.cookies.extend(cookies);
            self.save(&p)?;
            if merged {
                r.merged.push(name);
            } else {
                r.added.push(name);
            }
        }
        let marker = serde_json::json!({
            "at": now_ms(),
            "profiles": r.merged.iter().chain(&r.added).collect::<Vec<_>>(),
        });
        self.kv.put(
            ENV_META_TABLE,
            META_HTTP_MIGRATED.as_bytes(),
            marker.to_string().as_bytes(),
        )?;
        Ok(r)
    }

    /// Startup work: seed the defaults, then migrate the HTTP envs once.
    /// Returns the log lines.
    pub fn prepare(&self) -> Vec<String> {
        let mut out = Vec::new();
        match self.seed_defaults() {
            Ok(made) if !made.is_empty() => {
                out.push(format!("env: seeded profiles {}", made.join(", ")))
            }
            Ok(_) => {}
            Err(e) => out.push(format!("env: seed failed: {e}")),
        }
        match self.migrate_http_envs() {
            Ok(r) => out.extend(r.log_lines()),
            Err(e) => out.push(format!("env: HTTP env migration failed: {e}")),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::tests::MemKv;
    use std::sync::Arc;

    fn mem() -> (EnvStore, KvHandle) {
        let kv: KvHandle = Arc::new(MemKv::default());
        (EnvStore::new(kv.clone()), kv)
    }

    fn pairs(d: &Dotenv) -> Vec<(&str, &str)> {
        d.pairs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    /// Plan test 10 (seed): the five profiles, in order - and seeding
    /// again does nothing.
    #[test]
    fn seed_has_the_five_profiles_and_is_idempotent() {
        let (s, _) = mem();
        assert_eq!(s.seed_defaults().unwrap().len(), 5);
        assert_eq!(s.list().unwrap(), DEFAULT_PROFILES);
        assert!(
            s.seed_defaults().unwrap().is_empty(),
            "second seed is a no-op"
        );
        let mut dev = s.load("dev").unwrap().unwrap();
        dev.set("A", "1");
        s.save(&dev).unwrap();
        s.remove("sandbox").unwrap();
        assert!(s.seed_defaults().unwrap().is_empty());
        assert_eq!(s.list().unwrap(), ["local", "dev", "qa", "prod"]);
        assert_eq!(s.load("dev").unwrap().unwrap().vars.len(), 1, "untouched");
        assert!(s.prepare().is_empty(), "a warm start logs nothing");
    }

    /// Plan test 10 (migration): same-named envs merge (HTTP wins a
    /// conflict, flagged), others become profiles, the old rows stay,
    /// and it runs once.
    #[test]
    fn http_migration_merges_flags_conflicts_and_runs_once() {
        let (s, kv) = mem();
        s.seed_defaults().unwrap();
        let mut dev = s.load("dev").unwrap().unwrap();
        dev.set("BASE_URL", "http://old");
        dev.set("KEEP", "k");
        s.save(&dev).unwrap();
        let http_dev = serde_json::json!({
            "name": "dev",
            "vars": [
                {"key": "BASE_URL", "value": "http://dev.example", "enabled": true},
                {"key": "API_TOKEN", "value": "t0k", "enabled": true},
                {"key": "OFF", "value": "x", "enabled": false},
            ],
            "cookies": [{"name": "sid", "value": "1"}],
        });
        let http_stage = serde_json::json!({"name": "staging", "vars": {"HOST": "stage"}});
        kv.put(HTTP_ENVS_TABLE, b"dev", http_dev.to_string().as_bytes())
            .unwrap();
        kv.put(
            HTTP_ENVS_TABLE,
            b"staging",
            http_stage.to_string().as_bytes(),
        )
        .unwrap();

        let r = s.migrate_http_envs().unwrap();
        assert!(!r.skipped);
        assert_eq!(r.merged, ["dev"]);
        assert_eq!(r.added, ["staging"]);
        assert_eq!(r.conflicts, [("dev".to_string(), "BASE_URL".to_string())]);
        assert_eq!(r.disabled, [("dev".to_string(), "OFF".to_string())]);
        assert!(
            r.log_lines()
                .iter()
                .any(|l| l.contains("conflict") && l.contains("BASE_URL")),
            "the conflict is logged: {:?}",
            r.log_lines()
        );

        let dev = s.load("dev").unwrap().unwrap();
        assert_eq!(dev.get("BASE_URL").unwrap().value, "http://dev.example");
        assert_eq!(dev.get("KEEP").unwrap().value, "k");
        assert!(dev.get("API_TOKEN").unwrap().secret, "flagged by name");
        assert!(!dev.get("BASE_URL").unwrap().secret);
        assert!(dev.get("OFF").is_none());
        assert_eq!(dev.cookies.len(), 1);
        assert_eq!(
            s.load("staging")
                .unwrap()
                .unwrap()
                .get("HOST")
                .unwrap()
                .value,
            "stage"
        );
        assert_eq!(
            kv.len(HTTP_ENVS_TABLE).unwrap(),
            2,
            "old rows left in place"
        );
        assert!(
            kv.get(ENV_META_TABLE, META_HTTP_MIGRATED.as_bytes())
                .unwrap()
                .is_some()
        );

        // Once only - even if the old rows change.
        kv.put(HTTP_ENVS_TABLE, b"late", br#"{"name":"late"}"#)
            .unwrap();
        assert!(s.migrate_http_envs().unwrap().skipped);
        assert!(s.load("late").unwrap().is_none());
    }

    /// Plan test 10 (`.env`): quotes, `export`, comments; secrets flagged
    /// by name; bad lines reported with numbers.
    #[test]
    fn dotenv_parses_quotes_export_comments_and_reports_bad_lines() {
        let text = "# a comment\n\
                    \n\
                    DB_URL=postgres://u@h/db\n\
                    export API_KEY=\"abc \\\"q\\\" \\n end\" # trailing\n\
                    SINGLE='lit $X \\n'\n\
                    SPACED = value with spaces   # note\n\
                    HASH=a#b\n\
                    EMPTY=\n\
                    NOEQUALS\n\
                    9BAD=x\n\
                    OPEN=\"never closed\n\
                    DB_URL=postgres://second\n";
        let d = parse_dotenv(text);
        assert_eq!(
            pairs(&d),
            [
                ("DB_URL", "postgres://second"),
                ("API_KEY", "abc \"q\" \n end"),
                ("SINGLE", "lit $X \\n"),
                ("SPACED", "value with spaces"),
                ("HASH", "a#b"),
                ("EMPTY", ""),
            ]
        );
        let lines: Vec<usize> = d.errors.iter().map(|e| e.line).collect();
        assert_eq!(lines, [9, 10, 11]);
        assert!(d.error_summary().starts_with("line 9: expected KEY=value"));

        let mut p = EnvProfile::new("dev");
        let c = p.merge_pairs(&d.pairs);
        assert_eq!((c.added, c.replaced), (6, 0));
        assert!(p.get("API_KEY").unwrap().secret);
        assert!(!p.get("DB_URL").unwrap().secret);
        for k in [
            "DB_PASSWORD",
            "github_token",
            "ConnectionString",
            "conn_str",
            "SENTRY_DSN",
            "apikey",
            "client-secret",
        ] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["BASE_URL", "HOST", "PORT", "USER"] {
            assert!(!is_secret_key(k), "{k}");
        }
    }

    /// Plan test 10 (export): `to_dotenv` reads back to the same vars.
    #[test]
    fn export_reproduces_the_vars() {
        let mut p = EnvProfile::new("qa");
        for (k, v) in [
            ("PLAIN", "abc"),
            ("EMPTY", ""),
            ("SPACES", "  padded  "),
            ("QUOTES", "say \"hi\" and 'bye'"),
            ("HASH", "x #y"),
            ("MULTI", "line1\nline2\ttab\\slash"),
            ("DOLLAR", "$HOME/x"),
            ("EQ", "a=b=c"),
        ] {
            p.set(k, v);
        }
        let text = to_dotenv(&p.vars);
        let back = parse_dotenv(&text);
        assert!(back.errors.is_empty(), "{:?}\n{text}", back.errors);
        let want: Vec<(String, String)> = p
            .vars
            .iter()
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect();
        assert_eq!(back.pairs, want, "{text}");
        assert!(text.contains("PLAIN=abc\n"), "plain values stay unquoted");
    }

    #[test]
    fn masked_raw_text_keeps_stored_secrets_unless_replaced() {
        let mut p = EnvProfile::new("prod");
        p.set("HOST", "h");
        p.set("API_TOKEN", "real-secret");
        p.set("DB_PASSWORD", "pw");
        let (text, masked) = p.masked_dotenv(&HashSet::new());
        assert!(!text.contains("real-secret") && !text.contains("=pw"));
        assert_eq!(masked.len(), 2);
        // The user leaves API_TOKEN masked, replaces DB_PASSWORD, drops
        // HOST, adds NEW.
        let edited = text
            .replace("DB_PASSWORD=********", "DB_PASSWORD=new")
            .replace("HOST=h\n", "")
            + "NEW=1\n";
        let d = parse_dotenv(&edited);
        let c = p.replace_from_pairs(&d.pairs, &masked);
        assert_eq!(
            c,
            RawCounts {
                added: 1,
                changed: 1,
                unchanged: 1,
                removed: 1
            }
        );
        assert_eq!(p.get("API_TOKEN").unwrap().value, "real-secret");
        assert_eq!(p.get("DB_PASSWORD").unwrap().value, "new");
        assert!(p.get("DB_PASSWORD").unwrap().secret, "flag kept");
        assert!(p.get("HOST").is_none());
        // Revealed before entering: the real value is in the text.
        let reveal: HashSet<String> = ["API_TOKEN".to_string()].into();
        let (text, masked) = p.masked_dotenv(&reveal);
        assert!(text.contains("API_TOKEN=real-secret"));
        assert!(!masked.contains("API_TOKEN"));
    }

    #[test]
    fn save_keeps_history_restore_and_cookies() {
        let (s, _) = mem();
        let mut p = EnvProfile::new("dev");
        s.save(&p).unwrap();
        for i in 0..25 {
            p.set("V", &i.to_string());
            s.save(&p).unwrap();
        }
        let h = s.history("dev").unwrap();
        assert_eq!(h.len(), ENV_HISTORY_KEEP);
        assert_eq!(h[0].profile.get("V").unwrap().value, "23");
        // A cookie-only change is not a version.
        s.set_cookies("dev", vec![serde_json::json!({"name": "c"})])
            .unwrap();
        assert_eq!(s.history("dev").unwrap().len(), ENV_HISTORY_KEEP);
        assert_eq!(s.load("dev").unwrap().unwrap().cookies.len(), 1);
        let target = h
            .iter()
            .find(|e| e.profile.get("V").unwrap().value == "10")
            .unwrap();
        let g = generation();
        let restored = s.restore("dev", &target.id).unwrap();
        assert!(generation() > g, "writes bump the generation");
        assert_eq!(restored.get("V").unwrap().value, "10");
        assert_eq!(restored.cookies.len(), 1, "the jar stays");
        assert_eq!(
            s.history("dev").unwrap()[0].profile.get("V").unwrap().value,
            "24"
        );
        assert!(s.restore("qa", &target.id).is_err());
        assert!(s.save(&EnvProfile::new("../x")).is_err());
        assert!(s.saved_ms("dev").unwrap().is_some());
        s.remove("dev").unwrap();
        assert!(s.load("dev").unwrap().is_none());
    }

    /// The store over the real backend.
    #[test]
    fn round_trips_through_lance() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!(
            "kludge-envstore-lance-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let lance = crate::LanceStore::open(dir.join("lance"), rt.handle().clone()).unwrap();
        let s = EnvStore::new(Arc::new(lance));
        assert!(!s.prepare().is_empty(), "first start seeds");
        let mut p = s.load("local").unwrap().unwrap();
        p.set("DB_URL", "postgres://x");
        s.save(&p).unwrap();
        assert_eq!(s.load("local").unwrap().unwrap(), p);
        assert_eq!(s.list().unwrap(), DEFAULT_PROFILES);
        drop(s);
        drop(rt);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
