//! The profile model, pure: an [`EnvProfile`] is a named set of
//! `KEY=value` pairs in two parts - [`Section::Http`] (what `{{KEY}}`
//! resolves in the HTTP tab) and [`Section::Env`] (exported as process
//! environment to what a session spawns) - plus the HTTP tab's cookie
//! jar. `.env` text is read by [`parse_dotenv`] / [`parse_sections`] and
//! written by [`to_dotenv`] / [`to_sectioned_dotenv`]; [`is_secret_key`]
//! is the "looks like a secret" rule.
//!
//! No storage and no UI here: `kludge-storage` keeps the rows (and
//! re-exports this crate), `kludge-tab-api`'s profile grid draws them.
//! That split is what lets the grid live in the tab API without pulling
//! the database into every tab's build.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// The profiles an empty table is seeded with, in display order.
pub const DEFAULT_PROFILES: [&str; 5] = ["local", "dev", "qa", "prod", "sandbox"];
/// A profile whose vars back every other profile's (`{{KEY}}` falls
/// back to it when the active profile has no such key).
pub const SHARED_PROFILE: &str = "shared";
/// How a secret value is drawn.
pub const MASK: &str = "********";

/// The cloud keys every new profile carries in its `env` part, empty
/// (the five defaults when seeded, `n` / `C` in the profile editors, and
/// once at startup for profiles that predate them). Empty means unset:
/// the Cloud tab treats it as missing, and [`EnvProfile::child_env`]
/// leaves an empty one out (inherit) rather than unsetting the variable.
/// No Valkey key: Valkey connections are managed in the Cloud tab (`n`),
/// not as profile keys. `S3_BUCKETS` / `DYNAMODB_TABLES` name the
/// buckets / tables a resource-scoped role may browse without listing.
/// No `ADAPT_*` key: the Adapt view discovers its tables (the v3.29
/// seed of seven is undone once by `kludge-storage`'s `cloud_keys_v5`).
pub const CLOUD_SEED_KEYS: [&str; 9] = [
    "AWS_REGION",
    "CLOUD_LOGIN_URL",
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "CLOUD_ROLE",
    "CLOUD_ACCOUNT",
    "CLOUD_LOGIN_CMD",
    "S3_BUCKETS",
    "DYNAMODB_TABLES",
];

/// A profile name as stored and compared: trimmed and lowercased. Names
/// are case-insensitive (`QA` is `qa`); every create / import / rename /
/// lookup goes through this.
pub fn normalize_profile_name(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// The two parts of a profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    /// `{{KEY}}` in the HTTP tab (resolved first).
    Http,
    /// Process environment for what the session spawns (and the
    /// `{{KEY}}` fallback after `http`).
    #[default]
    Env,
}

impl Section {
    /// Both, in display order.
    pub const ALL: [Section; 2] = [Section::Http, Section::Env];

    /// `http` / `env`.
    pub fn label(self) -> &'static str {
        match self {
            Section::Http => "http",
            Section::Env => "env",
        }
    }

    /// Parse `http` / `env` (case-insensitive, trimmed).
    pub fn parse(s: &str) -> Option<Section> {
        match s.trim().to_ascii_lowercase().as_str() {
            "http" => Some(Section::Http),
            "env" => Some(Section::Env),
            _ => None,
        }
    }

    /// The raw-text marker line, `# [http]` / `# [env]`.
    pub fn marker(self) -> String {
        format!("# [{}]", self.label())
    }
}

/// `Some(section)` when `line` is a `# [http]` / `# [env]` marker.
pub fn section_marker(line: &str) -> Option<Section> {
    let t = line.trim();
    let rest = t.strip_prefix('#')?.trim();
    let inner = rest.strip_prefix('[')?.strip_suffix(']')?;
    Section::parse(inner)
}

/// One variable of a profile. Its `Debug` never prints the value (a
/// profile value is a secret more often than not), only its length.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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

    /// Whether its value is drawn as [`MASK`] until revealed: the
    /// [`is_masked_var`] rule.
    pub fn is_masked(&self) -> bool {
        is_masked_var(&self.key, &self.value, self.secret)
    }
}

impl std::fmt::Debug for EnvVar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvVar")
            .field("key", &self.key)
            .field(
                "value",
                &format_args!("<{} bytes, not shown>", self.value.len()),
            )
            .field("secret", &self.secret)
            .finish()
    }
}

/// The one "hide this value" rule for a `key = value` pair (`profile
/// show`, `http show`, `kludge db`, the DB view): flagged `secret` or a
/// secret-looking key ([`is_secret_key`]); an empty value hides nothing.
pub fn is_masked_var(key: &str, value: &str, secret: bool) -> bool {
    (secret || is_secret_key(key)) && !value.is_empty()
}

/// A named profile: its HTTP vars, its env vars (both ordered) and its
/// cookie jar.
///
/// The stored JSON keeps the HTTP part under `vars` (the field's name
/// before the split), so rows written by earlier versions load with an
/// empty `env`; `http` is accepted as an alias. Its `Debug` shows the
/// vars through [`EnvVar`]'s (no value) and only counts the cookies.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvProfile {
    pub name: String,
    #[serde(default, rename = "vars", alias = "http")]
    pub http: Vec<EnvVar>,
    #[serde(default)]
    pub env: Vec<EnvVar>,
    /// The HTTP tab's cookies for this profile, opaque here.
    #[serde(default)]
    pub cookies: Vec<serde_json::Value>,
}

impl std::fmt::Debug for EnvProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvProfile")
            .field("name", &self.name)
            .field("http", &self.http)
            .field("env", &self.env)
            .field(
                "cookies",
                &format_args!("<{} cookie(s), not shown>", self.cookies.len()),
            )
            .finish()
    }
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

impl RawCounts {
    fn add(&mut self, o: RawCounts) {
        self.added += o.added;
        self.changed += o.changed;
        self.unchanged += o.unchanged;
        self.removed += o.removed;
    }
}

impl EnvProfile {
    /// An empty profile.
    /// An empty profile called `name` (normalized: lowercase).
    pub fn new(name: &str) -> Self {
        Self {
            name: normalize_profile_name(name),
            ..Self::default()
        }
    }

    /// [`EnvProfile::new`] plus the empty [`CLOUD_SEED_KEYS`] in the `env`
    /// part: what the seed and the editors' `n` / `C` create.
    pub fn new_seeded(name: &str) -> Self {
        let mut p = Self::new(name);
        p.ensure_cloud_keys();
        p
    }

    /// Add each [`CLOUD_SEED_KEYS`] key missing from the `env` part, empty
    /// (a key already set in either part is left alone, value untouched).
    /// Returns how many were added.
    pub fn ensure_cloud_keys(&mut self) -> usize {
        self.ensure_keys(&CLOUD_SEED_KEYS)
    }

    /// Add each of `keys` missing from both parts to the `env` part,
    /// empty (a later seed generation adding only its new keys). Returns
    /// how many were added.
    pub fn ensure_keys(&mut self, keys: &[&str]) -> usize {
        let mut added = 0;
        for &k in keys {
            if self.get(Section::Env, k).is_none() && self.get(Section::Http, k).is_none() {
                self.env.push(EnvVar::new(k, ""));
                added += 1;
            }
        }
        added
    }

    /// The vars of one part.
    pub fn vars(&self, s: Section) -> &Vec<EnvVar> {
        match s {
            Section::Http => &self.http,
            Section::Env => &self.env,
        }
    }

    /// The vars of one part, mutably.
    pub fn vars_mut(&mut self, s: Section) -> &mut Vec<EnvVar> {
        match s {
            Section::Http => &mut self.http,
            Section::Env => &mut self.env,
        }
    }

    /// Both parts' vars equal `other`'s (cookies and name ignored).
    pub fn same_vars(&self, other: &EnvProfile) -> bool {
        self.http == other.http && self.env == other.env
    }

    /// Vars in both parts.
    pub fn var_count(&self) -> usize {
        self.http.len() + self.env.len()
    }

    /// The var called `key` in part `s`.
    pub fn get(&self, s: Section, key: &str) -> Option<&EnvVar> {
        self.vars(s).iter().find(|v| v.key == key)
    }

    /// `key` as `{{KEY}}` sees it: the `http` part first, then `env`.
    pub fn lookup(&self, key: &str) -> Option<&EnvVar> {
        self.get(Section::Http, key)
            .or_else(|| self.get(Section::Env, key))
    }

    /// Set `key` to `value` in part `s`: in place when it exists (its
    /// secret flag kept), else appended, secret by [`is_secret_key`].
    pub fn set(&mut self, s: Section, key: &str, value: &str) -> SetOutcome {
        let vars = self.vars_mut(s);
        match vars.iter_mut().find(|v| v.key == key) {
            Some(v) if v.value == value => SetOutcome::Unchanged,
            Some(v) => {
                v.value = value.to_string();
                SetOutcome::Replaced
            }
            None => {
                vars.push(EnvVar::new(key, value));
                SetOutcome::Added
            }
        }
    }

    /// [`EnvProfile::set`] every pair into part `s`, counting.
    pub fn merge_pairs(&mut self, s: Section, pairs: &[(String, String)]) -> MergeCounts {
        let mut c = MergeCounts::default();
        for (k, v) in pairs {
            match self.set(s, k, v) {
                SetOutcome::Added => c.added += 1,
                SetOutcome::Replaced => c.replaced += 1,
                SetOutcome::Unchanged => c.unchanged += 1,
            }
        }
        c
    }

    /// Merge whole vars into part `s` (a copy from another profile):
    /// values as [`EnvProfile::merge_pairs`], and a copied secret stays
    /// secret.
    pub fn merge_vars(&mut self, s: Section, vars: &[EnvVar]) -> MergeCounts {
        let mut c = MergeCounts::default();
        for v in vars {
            match self.set(s, &v.key, &v.value) {
                SetOutcome::Added => c.added += 1,
                SetOutcome::Replaced => c.replaced += 1,
                SetOutcome::Unchanged => c.unchanged += 1,
            }
            if v.secret
                && let Some(mine) = self.vars_mut(s).iter_mut().find(|m| m.key == v.key)
            {
                mine.secret = true;
            }
        }
        c
    }

    /// Remove `key` from part `s`; `true` when it was there.
    pub fn remove(&mut self, s: Section, key: &str) -> bool {
        let vars = self.vars_mut(s);
        let before = vars.len();
        vars.retain(|v| v.key != key);
        vars.len() != before
    }

    /// `key -> value` for `{{KEY}}`: every `env` var, overridden by the
    /// `http` var of the same name.
    pub fn vars_map(&self) -> BTreeMap<String, String> {
        self.env
            .iter()
            .chain(self.http.iter())
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect()
    }

    /// The `env` part as `(key, value)` pairs, in order: what a session
    /// exports to its children. An empty value means "unset it".
    pub fn child_env(&self) -> Vec<(String, String)> {
        self.env
            .iter()
            // An empty seeded cloud key is a placeholder, not a request to
            // unset the variable: leave it out so the child inherits it.
            .filter(|v| !(v.value.is_empty() && CLOUD_SEED_KEYS.contains(&v.key.as_str())))
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect()
    }

    /// Both parts as raw `.env` text under `# [http]` / `# [env]`
    /// markers, every secret not in `revealed` written as [`MASK`], plus
    /// the `(section, key)`s that were masked (what
    /// [`EnvProfile::replace_from_sections`] needs back).
    pub fn masked_dotenv(
        &self,
        revealed: &HashSet<(Section, String)>,
    ) -> (String, HashSet<(Section, String)>) {
        let mut masked = HashSet::new();
        let mut out = String::new();
        for s in Section::ALL {
            out.push_str(&s.marker());
            out.push('\n');
            for v in self.vars(s) {
                if v.secret && !revealed.contains(&(s, v.key.clone())) {
                    masked.insert((s, v.key.clone()));
                    out.push_str(&dotenv_line(&v.key, MASK));
                } else {
                    out.push_str(&dotenv_line(&v.key, &v.value));
                }
                out.push('\n');
            }
        }
        (out, masked)
    }

    /// Replace part `s` with `pairs` (in their order). A pair whose key
    /// is in `masked` and whose value is still exactly [`MASK`] keeps the
    /// stored value; an existing key keeps its secret flag, a new one
    /// gets [`is_secret_key`]. Keys not in `pairs` go.
    pub fn replace_from_pairs(
        &mut self,
        s: Section,
        pairs: &[(String, String)],
        masked: &HashSet<(Section, String)>,
    ) -> RawCounts {
        let mut c = RawCounts::default();
        let mut next = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            match self.get(s, k) {
                Some(old) => {
                    let value = if v == MASK && masked.contains(&(s, k.clone())) {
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
            .vars(s)
            .iter()
            .filter(|v| !keep.contains(v.key.as_str()))
            .count();
        *self.vars_mut(s) = next;
        c
    }

    /// Both parts from a parsed raw text ([`parse_sections`]), as
    /// [`EnvProfile::replace_from_pairs`] each.
    pub fn replace_from_sections(
        &mut self,
        parsed: &SectionedDotenv,
        masked: &HashSet<(Section, String)>,
    ) -> RawCounts {
        let mut c = RawCounts::default();
        for s in Section::ALL {
            let part = self.replace_from_pairs(s, parsed.pairs(s), masked);
            c.add(part);
        }
        c
    }
}

/// The profile a template profile / environment fills: `sandbox.example`,
/// `sandbox-example` and `sandbox_example` (any case) are templates of
/// `sandbox`. `None` for an ordinary name.
pub fn template_base(name: &str) -> Option<String> {
    let lower = name.trim().to_ascii_lowercase();
    let base = [".example", "-example", "_example"]
        .iter()
        .find_map(|suf| lower.strip_suffix(suf))?;
    (!base.is_empty()).then(|| base.to_string())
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
/// `(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)`,
/// except keys ending `_PATH` / `_URL` / `_HOST` / `_ENDPOINT` / `_NAME` /
/// `_ORDER` - a token's location or label is not a secret.
pub fn is_secret_key(key: &str) -> bool {
    // A location or label that merely mentions a token is not a secret:
    // `X_OAUTH_TOKEN_PATH`, `TOKEN_URL`, `TOKEN_ENDPOINT`, `TOKEN_NAME`.
    static NOT_SECRET_SUFFIX: [&str; 6] = ["_PATH", "_URL", "_HOST", "_ENDPOINT", "_NAME", "_ORDER"];
    let upper = key.to_ascii_uppercase();
    if NOT_SECRET_SUFFIX.iter().any(|s| upper.ends_with(s)) {
        return false;
    }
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

fn summary(errors: &[DotenvError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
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
        summary(&self.errors)
    }
}

/// Parsed `.env` text with `# [http]` / `# [env]` markers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionedDotenv {
    pub http: Vec<(String, String)>,
    pub env: Vec<(String, String)>,
    pub errors: Vec<DotenvError>,
    /// The text had at least one marker.
    pub marked: bool,
}

impl SectionedDotenv {
    /// The pairs of one part.
    pub fn pairs(&self, s: Section) -> &Vec<(String, String)> {
        match s {
            Section::Http => &self.http,
            Section::Env => &self.env,
        }
    }

    fn pairs_mut(&mut self, s: Section) -> &mut Vec<(String, String)> {
        match s {
            Section::Http => &mut self.http,
            Section::Env => &mut self.env,
        }
    }

    /// Pairs in both parts.
    pub fn len(&self) -> usize {
        self.http.len() + self.env.len()
    }

    /// No pairs at all.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The errors as one status-line string.
    pub fn error_summary(&self) -> String {
        summary(&self.errors)
    }
}

/// One line: `None` for blank / comment lines, else the pair or the error.
fn parse_line(i: usize, raw: &str) -> Option<Result<(String, String), DotenvError>> {
    let line = raw.trim_start();
    if line.trim().is_empty() || line.starts_with('#') {
        return None;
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
        return Some(Err(err(format!(
            "expected KEY=value, got `{}`",
            clip(line.trim())
        ))));
    };
    let key = k.trim();
    if !is_valid_key(key) {
        return Some(Err(err(format!("bad key `{}`", clip(key)))));
    }
    Some(parse_value(v).map(|v| (key.to_string(), v)).map_err(err))
}

fn push_pair(pairs: &mut Vec<(String, String)>, key: String, value: String) {
    match pairs.iter_mut().find(|(k, _)| *k == key) {
        Some(p) => p.1 = value,
        None => pairs.push((key, value)),
    }
}

/// Parse `.env` text: `KEY=value`, `export KEY=value`, `"double"` (with
/// `\n \t \r \" \\ \$` escapes) and `'single'` (literal) quotes, `#`
/// comments (whole-line, or after whitespace in an unquoted value) and
/// blank lines. Bad lines are reported with their number. Section
/// markers are comments here.
pub fn parse_dotenv(text: &str) -> Dotenv {
    let mut out = Dotenv::default();
    for (i, raw) in text.lines().enumerate() {
        match parse_line(i, raw) {
            None => {}
            Some(Ok((k, v))) => push_pair(&mut out.pairs, k, v),
            Some(Err(e)) => out.errors.push(e),
        }
    }
    out
}

/// [`parse_dotenv`] with `# [http]` / `# [env]` markers: each pair goes
/// to the part of the last marker above it, and lines before any marker
/// to `default`.
pub fn parse_sections(text: &str, default: Section) -> SectionedDotenv {
    let mut out = SectionedDotenv::default();
    let mut cur = default;
    for (i, raw) in text.lines().enumerate() {
        if let Some(s) = section_marker(raw) {
            cur = s;
            out.marked = true;
            continue;
        }
        match parse_line(i, raw) {
            None => {}
            Some(Ok((k, v))) => push_pair(out.pairs_mut(cur), k, v),
            Some(Err(e)) => out.errors.push(e),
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

/// Both parts as `.env` text under `# [http]` / `# [env]` markers (a part
/// with no vars is left out), real values. [`parse_sections`] reads it
/// back.
pub fn to_sectioned_dotenv(http: &[EnvVar], env: &[EnvVar]) -> String {
    let mut out = String::new();
    for (s, vars) in [(Section::Http, http), (Section::Env, env)] {
        if vars.is_empty() {
            continue;
        }
        out.push_str(&s.marker());
        out.push('\n');
        out.push_str(&to_dotenv(vars));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(d: &[(String, String)]) -> Vec<(&str, &str)> {
        d.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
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
            pairs(&d.pairs),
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
        let c = p.merge_pairs(Section::Env, &d.pairs);
        assert_eq!((c.added, c.replaced), (6, 0));
        assert!(p.get(Section::Env, "API_KEY").unwrap().secret);
        assert!(!p.get(Section::Env, "DB_URL").unwrap().secret);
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
        assert!(is_masked_var("X-Api-Key", "k", false));
        assert!(is_masked_var("Accept", "k", true));
        assert!(!is_masked_var("Accept", "k", false));
        assert!(!is_masked_var("API_TOKEN", "", true), "empty hides nothing");
        assert!(!is_secret_key("Authorization"));
        for k in [
            "BASE_URL",
            "HOST",
            "PORT",
            "USER",
            // a token's location or label, not the token
            "JWT_OAUTH_TOKEN_PATH",
            "TOKEN_URL",
            "token_endpoint",
            "SECRET_NAME",
        ] {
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
            p.set(Section::Http, k, v);
        }
        let text = to_dotenv(&p.http);
        let back = parse_dotenv(&text);
        assert!(back.errors.is_empty(), "{:?}\n{text}", back.errors);
        let want: Vec<(String, String)> = p
            .http
            .iter()
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect();
        assert_eq!(back.pairs, want, "{text}");
        assert!(text.contains("PLAIN=abc\n"), "plain values stay unquoted");
    }

    #[test]
    fn masked_raw_text_keeps_stored_secrets_unless_replaced() {
        let mut p = EnvProfile::new("prod");
        p.set(Section::Http, "HOST", "h");
        p.set(Section::Http, "API_TOKEN", "real-secret");
        p.set(Section::Env, "DB_PASSWORD", "pw");
        let (text, masked) = p.masked_dotenv(&HashSet::new());
        assert!(!text.contains("real-secret") && !text.contains("=pw"));
        assert!(text.starts_with("# [http]\n") && text.contains("# [env]\n"));
        assert_eq!(masked.len(), 2);
        // The user leaves API_TOKEN masked, replaces DB_PASSWORD, drops
        // HOST, adds NEW (to env).
        let edited = text
            .replace("DB_PASSWORD=********", "DB_PASSWORD=new")
            .replace("HOST=h\n", "")
            + "NEW=1\n";
        let d = parse_sections(&edited, Section::Env);
        assert!(d.errors.is_empty());
        let c = p.replace_from_sections(&d, &masked);
        assert_eq!(
            c,
            RawCounts {
                added: 1,
                changed: 1,
                unchanged: 1,
                removed: 1
            }
        );
        assert_eq!(
            p.get(Section::Http, "API_TOKEN").unwrap().value,
            "real-secret"
        );
        assert_eq!(p.get(Section::Env, "DB_PASSWORD").unwrap().value, "new");
        assert!(
            p.get(Section::Env, "DB_PASSWORD").unwrap().secret,
            "flag kept"
        );
        assert!(p.get(Section::Http, "HOST").is_none());
        assert_eq!(p.get(Section::Env, "NEW").unwrap().value, "1");
        // Revealed before entering: the real value is in the text.
        let reveal: HashSet<(Section, String)> = [(Section::Http, "API_TOKEN".to_string())].into();
        let (text, masked) = p.masked_dotenv(&reveal);
        assert!(text.contains("API_TOKEN=real-secret"));
        assert!(!masked.contains(&(Section::Http, "API_TOKEN".to_string())));
    }

    /// Raw text with both parts round-trips; lines before a marker go to
    /// the default part.
    #[test]
    fn sections_round_trip_and_unmarked_lines_take_the_default() {
        let mut p = EnvProfile::new("dev");
        p.set(Section::Http, "BASE_URL", "http://x");
        p.set(Section::Env, "RUST_LOG", "debug");
        p.set(Section::Env, "HTTP_PORT", "8080");
        let text = to_sectioned_dotenv(&p.http, &p.env);
        let back = parse_sections(&text, Section::Env);
        assert!(back.marked && back.errors.is_empty());
        assert_eq!(pairs(&back.http), [("BASE_URL", "http://x")]);
        assert_eq!(
            pairs(&back.env),
            [("RUST_LOG", "debug"), ("HTTP_PORT", "8080")]
        );

        let mixed = "A=1\n#[http]\nB=2\n  # [ENV]  \nC=3\n";
        let d = parse_sections(mixed, Section::Env);
        assert_eq!(pairs(&d.env), [("A", "1"), ("C", "3")]);
        assert_eq!(pairs(&d.http), [("B", "2")]);
        let d = parse_sections("A=1\n", Section::Http);
        assert!(!d.marked);
        assert_eq!(pairs(&d.http), [("A", "1")]);
        // A marker is a comment to the plain parser.
        assert_eq!(parse_dotenv(mixed).pairs.len(), 3);
    }

    /// `{{KEY}}` precedence inside one profile: http over env.
    #[test]
    fn lookup_and_vars_map_prefer_http() {
        let mut p = EnvProfile::new("dev");
        p.set(Section::Env, "HOST", "env-host");
        p.set(Section::Env, "ONLY_ENV", "e");
        p.set(Section::Http, "HOST", "http-host");
        assert_eq!(p.lookup("HOST").unwrap().value, "http-host");
        assert_eq!(p.lookup("ONLY_ENV").unwrap().value, "e");
        let m = p.vars_map();
        assert_eq!(m["HOST"], "http-host");
        assert_eq!(m["ONLY_ENV"], "e");
        assert_eq!(
            p.child_env(),
            [
                ("HOST".to_string(), "env-host".to_string()),
                ("ONLY_ENV".to_string(), "e".to_string())
            ]
        );
    }

    /// A row stored before the split (`vars` only) loads with an empty
    /// `env`; the HTTP part is still written as `vars`.
    #[test]
    fn a_legacy_row_loads_with_an_empty_env_part() {
        let legacy = r#"{"name":"dev","vars":[{"key":"A","value":"1","secret":false}]}"#;
        let p: EnvProfile = serde_json::from_str(legacy).unwrap();
        assert_eq!(p.http.len(), 1);
        assert!(p.env.is_empty());
        let json = serde_json::to_value(&p).unwrap();
        assert!(json.get("vars").is_some() && json.get("env").is_some());
        let aliased: EnvProfile =
            serde_json::from_str(r#"{"name":"x","http":[{"key":"B"}]}"#).unwrap();
        assert_eq!(aliased.http[0].key, "B");
    }

    #[test]
    fn template_base_strips_the_example_suffixes_any_case() {
        assert_eq!(template_base("sandbox.example").as_deref(), Some("sandbox"));
        assert_eq!(template_base("Sandbox.Example").as_deref(), Some("sandbox"));
        assert_eq!(template_base("svc-EXAMPLE").as_deref(), Some("svc"));
        assert_eq!(template_base("svc_example").as_deref(), Some("svc"));
        assert_eq!(template_base("example"), None);
        assert_eq!(template_base(".example"), None);
        assert_eq!(template_base("dev"), None);
    }

    /// `Debug` of a var and of a whole profile names keys, never a value
    /// or a cookie (security baseline: no secret in a log line).
    #[test]
    fn debug_never_shows_a_value_or_a_cookie() {
        let mut p = EnvProfile::new("dev");
        p.set(Section::Http, "API_KEY", "sk-test-not-a-real-key-0001");
        p.set(Section::Env, "DB_URL", "postgres://u:hunter2-fake@h/db");
        p.cookies.push(serde_json::json!({"name": "sid", "value": "cookie-fake-0002"}));
        let shown = format!("{p:?} {:?}", p.http[0]);
        for secret in ["sk-test-not-a-real-key-0001", "hunter2-fake", "cookie-fake-0002"] {
            assert!(!shown.contains(secret), "{secret} leaked: {shown}");
        }
        assert!(shown.contains("API_KEY") && shown.contains("DB_URL"), "{shown}");
        assert!(shown.contains("1 cookie(s)"), "{shown}");
    }
}
