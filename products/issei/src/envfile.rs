//! The `.env` text format.
//!
//! issei keeps values in SQLite; this module only *imports* text (a
//! project's sample, what the user's editor wrote) and *exports* it (the
//! `.env` written at launch, the file handed to the editor). An
//! [`EnvDoc`] keeps every line — comments, blanks, bad lines — so a file
//! parsed and written back is byte-identical, and the comment block
//! above each key travels with the key into the store.
//!
//! The value grammar (quotes, escapes, `export`, inline comments) and
//! the secret-key rule are copied from kludge-profiles so both tools
//! read the same file the same way.

use std::sync::OnceLock;

use crate::model::EnvVar;

/// One line of a `.env` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvLine {
    Blank,
    /// The whole line, `#` included.
    Comment(String),
    Pair {
        key: String,
        value: String,
        /// The original line, kept verbatim until the value changes.
        raw: Option<String>,
        export: bool,
    },
    /// A line that did not parse; kept verbatim.
    Invalid {
        raw: String,
        error: String,
    },
}

/// A `.env` file as lines. Never fails to parse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvDoc {
    pub lines: Vec<EnvLine>,
}

impl EnvDoc {
    /// Parse text; bad lines become [`EnvLine::Invalid`] and round-trip
    /// verbatim. A key given twice keeps both lines (the last wins on
    /// `get`), so nothing is silently dropped.
    pub fn parse(text: &str) -> Self {
        let lines = text
            .lines()
            .map(|raw| {
                let t = raw.trim_start();
                if t.trim().is_empty() {
                    EnvLine::Blank
                } else if t.starts_with('#') {
                    EnvLine::Comment(raw.to_string())
                } else {
                    match parse_pair(raw) {
                        Ok((key, value, export)) => EnvLine::Pair {
                            key,
                            value,
                            raw: Some(raw.to_string()),
                            export,
                        },
                        Err(error) => EnvLine::Invalid {
                            raw: raw.to_string(),
                            error,
                        },
                    }
                }
            })
            .collect();
        Self { lines }
    }

    /// The last value for `key`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().rev().find_map(|l| match l {
            EnvLine::Pair { key: k, value, .. } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    /// Change the value of every line for `key`; `true` if one existed.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let mut hit = false;
        for l in &mut self.lines {
            if let EnvLine::Pair {
                key: k,
                value: v,
                raw,
                ..
            } = l
                && k == key
            {
                if v != value {
                    *v = value.to_string();
                    *raw = None;
                }
                hit = true;
            }
        }
        hit
    }

    /// `set`, or append a new pair at the end.
    pub fn upsert(&mut self, key: &str, value: &str) {
        if !self.set(key, value) {
            self.lines.push(EnvLine::Pair {
                key: key.to_string(),
                value: value.to_string(),
                raw: None,
                export: false,
            });
        }
    }

    /// Remove every line for `key`; `true` if any was.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.lines.len();
        self.lines
            .retain(|l| !matches!(l, EnvLine::Pair { key: k, .. } if k == key));
        self.lines.len() != before
    }

    /// Keys in order of first appearance.
    pub fn keys(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for l in &self.lines {
            if let EnvLine::Pair { key, .. } = l
                && !out.contains(&key.as_str())
            {
                out.push(key);
            }
        }
        out
    }

    /// `(key, value)` per key, first appearance order, last value.
    pub fn pairs(&self) -> Vec<(String, String)> {
        self.keys()
            .into_iter()
            .map(|k| (k.to_string(), self.get(k).unwrap_or_default().to_string()))
            .collect()
    }

    /// Lines that did not parse, with their 1-based numbers.
    pub fn errors(&self) -> Vec<(usize, String)> {
        self.lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| match l {
                EnvLine::Invalid { error, .. } => Some((i + 1, error.clone())),
                _ => None,
            })
            .collect()
    }

    /// The store's view of the document: one [`EnvVar`] per key, with
    /// the comment block directly above it (contiguous comment lines)
    /// and its position. Duplicates collapse to the first position and
    /// the last value.
    pub fn to_vars(&self) -> Vec<EnvVar> {
        let mut out: Vec<EnvVar> = Vec::new();
        let mut comment: Vec<&str> = Vec::new();
        for l in &self.lines {
            match l {
                EnvLine::Comment(c) => comment.push(c),
                EnvLine::Blank | EnvLine::Invalid { .. } => comment.clear(),
                EnvLine::Pair { key, value, .. } => {
                    if let Some(v) = out.iter_mut().find(|v| &v.key == key) {
                        v.value = value.clone();
                    } else {
                        let mut v = EnvVar::new(key.clone(), value.clone());
                        v.position = out.len() as i64;
                        v.comment = (!comment.is_empty()).then(|| comment.join("\n"));
                        v.required = comment
                            .iter()
                            .any(|c| c.to_ascii_lowercase().contains("required"));
                        out.push(v);
                    }
                    comment.clear();
                }
            }
        }
        out
    }

    /// `.env` text: every line as it was, changed pairs re-rendered.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            match l {
                EnvLine::Blank => {}
                EnvLine::Comment(c) => out.push_str(c),
                EnvLine::Invalid { raw, .. } => out.push_str(raw),
                EnvLine::Pair {
                    key,
                    value,
                    raw,
                    export,
                } => match raw {
                    Some(r) => out.push_str(r),
                    None => {
                        if *export {
                            out.push_str("export ");
                        }
                        out.push_str(&dotenv_line(key, value));
                    }
                },
            }
            out.push('\n');
        }
        out
    }
}

/// `.env` text from stored vars: each key's comment block, then
/// `KEY=value`, in position order, one blank line between commented
/// groups so the file reads like the sample it came from.
pub fn render_vars(vars: &[EnvVar]) -> String {
    let mut sorted: Vec<&EnvVar> = vars.iter().collect();
    sorted.sort_by_key(|v| v.position);
    let mut out = String::new();
    for v in sorted {
        if let Some(c) = &v.comment {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(c);
            out.push('\n');
        }
        out.push_str(&dotenv_line(&v.key, &v.value));
        out.push('\n');
    }
    out
}

/// `KEY=value`, `export KEY=value`; returns `(key, value, export)`.
fn parse_pair(raw: &str) -> Result<(String, String, bool), String> {
    let line = raw.trim_start();
    let (line, export) = match line
        .strip_prefix("export")
        .filter(|r| r.starts_with([' ', '\t']))
    {
        Some(r) => (r.trim_start(), true),
        None => (line, false),
    };
    let Some((k, v)) = line.split_once('=') else {
        return Err(format!("expected KEY=value, got `{}`", clip(line.trim())));
    };
    let key = k.trim();
    if !is_valid_key(key) {
        return Err(format!("bad key `{}`", clip(key)));
    }
    parse_value(v).map(|v| (key.to_string(), v, export))
}

/// True for a usable `.env` key: a letter or `_`, then letters, digits,
/// `_`, `.`, `-`.
pub fn is_valid_key(key: &str) -> bool {
    let mut cs = key.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The "looks like a secret" rule for keys (the one automatic signal a
/// key is a secret; an owner's mark always wins over it):
///
/// - `(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn|private[_-]?key)`
///   anywhere, or `credential` anywhere;
/// - a word (split on `_`, `-`, `.`) holding `PWD` (`DB_PWD`; not the
///   shell's own `PWD` / `OLDPWD`), or a word `AUTH` (`CLIENT_AUTH`,
///   `AUTH_HEADER`; not `AUTHOR`, not `OAUTH_…`), unless the name ends in
///   a switch's word ([`AUTH_SETTING_SUFFIX`]: `AUTH_ENABLED`, `AUTH_MODE`);
/// - a last word `KEY` (`KEY`, `ENCRYPTION_KEY`, `SIGNING_KEY`) or the
///   words `ACCESS_KEY` (`AWS_ACCESS_KEY_ID`), unless the word before
///   `KEY` names a lookup ([`LOOKUP_KEY_WORDS`]: `PORT_KEY`, `SORT_KEY`,
///   `PARTITION_KEY`, `PRIMARY_KEY`, `PUBLIC_KEY`, …; `CACHE_KEY_PREFIX`
///   does not end in `KEY` at all);
///
/// except keys ending `_PATH` / `_URL` / `_HOST` / `_ENDPOINT` / `_NAME` /
/// `_ORDER` — a token's location or label is not a secret.
pub fn is_secret_key(key: &str) -> bool {
    static NOT_SECRET_SUFFIX: [&str; 6] =
        ["_PATH", "_URL", "_HOST", "_ENDPOINT", "_NAME", "_ORDER"];
    let upper = key.to_ascii_uppercase();
    if NOT_SECRET_SUFFIX.iter().any(|s| upper.ends_with(s)) {
        return false;
    }
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    if RE
        .get_or_init(|| {
            regex::Regex::new(
                r"(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn|private[_-]?key|credential)",
            )
            .expect("secret-key regex")
        })
        .is_match(key)
    {
        return true;
    }
    let words: Vec<&str> = upper
        .split(['_', '-', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    if !matches!(upper.as_str(), "PWD" | "OLDPWD") && words.iter().any(|w| w.contains("PWD")) {
        return true;
    }
    if words.contains(&"AUTH") && !AUTH_SETTING_SUFFIX.iter().any(|s| upper.ends_with(s)) {
        return true;
    }
    if words.windows(2).any(|w| w == ["ACCESS", "KEY"]) {
        return true;
    }
    if words.last() == Some(&"KEY") {
        let before = words.len().checked_sub(2).map(|i| words[i]);
        return !before.is_some_and(|b| LOOKUP_KEY_WORDS.contains(&b));
    }
    false
}

/// A word before a last `KEY` that makes the name a lookup's, not a
/// secret's (`PORT_KEY` names the key holding a port).
pub const LOOKUP_KEY_WORDS: [&str; 18] = [
    "PORT",
    "SORT",
    "PARTITION",
    "PRIMARY",
    "FOREIGN",
    "HASH",
    "RANGE",
    "ROUTING",
    "LOOKUP",
    "CACHE",
    "GROUP",
    "PUBLIC",
    "MAP",
    "INDEX",
    "SHARD",
    "QUEUE",
    "TOPIC",
    "BUCKET",
];

/// The ends of an `AUTH` name that make it a switch or a label, not a
/// credential (`AUTH_ENABLED`, `AUTH_MODE`).
pub const AUTH_SETTING_SUFFIX: [&str; 8] = [
    "_ENABLED",
    "_DISABLED",
    "_MODE",
    "_TYPE",
    "_PROVIDER",
    "_METHOD",
    "_SCHEME",
    "_REQUIRED",
];

/// The one value that marks its key a secret whatever the name: a URL
/// with a password in it (`scheme://user:password@host…`, the password
/// not empty), as `DATABASE_URL` / `REDIS_URL` often are. No other value
/// is looked at.
pub fn is_secret_value(value: &str) -> bool {
    let v = value.trim();
    let Some((scheme, rest)) = v.split_once("://") else {
        return false;
    };
    let mut cs = scheme.chars();
    if !cs.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let Some((userinfo, _host)) = authority.rsplit_once('@') else {
        return false;
    };
    userinfo
        .split_once(':')
        .is_some_and(|(_, password)| !password.is_empty())
}

/// [`is_secret_key`] or [`is_secret_value`]: whether a key with this
/// value is taken as a secret when nobody said.
pub fn is_secret_pair(key: &str, value: &str) -> bool {
    is_secret_key(key) || is_secret_value(value)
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

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# --- server ---\n\
# The port the API listens on (required)\n\
PORT=3000\n\
\n\
# db\n\
DATABASE_URL=postgres://u@h/db\n\
export API_KEY=\"abc \\\"q\\\" \\n end\" # trailing\n\
SINGLE='lit $X \\n'\n\
SPACED = value with spaces   # note\n\
this is not a pair\n\
# MODELS_CONFIG=./models.toml\n\
EMPTY=\n";

    #[test]
    fn round_trips_byte_for_byte() {
        let doc = EnvDoc::parse(SAMPLE);
        assert_eq!(doc.render(), SAMPLE);
        assert_eq!(
            doc.errors(),
            vec![(10, "expected KEY=value, got `this is not a pair`".into())]
        );
    }

    #[test]
    fn values_follow_the_quote_rules() {
        let doc = EnvDoc::parse(SAMPLE);
        assert_eq!(doc.get("PORT"), Some("3000"));
        assert_eq!(doc.get("API_KEY"), Some("abc \"q\" \n end"));
        assert_eq!(doc.get("SINGLE"), Some("lit $X \\n"));
        assert_eq!(doc.get("SPACED"), Some("value with spaces"));
        assert_eq!(doc.get("EMPTY"), Some(""));
        assert_eq!(doc.get("MODELS_CONFIG"), None, "commented out");
        assert_eq!(
            doc.keys(),
            vec![
                "PORT",
                "DATABASE_URL",
                "API_KEY",
                "SINGLE",
                "SPACED",
                "EMPTY"
            ]
        );
    }

    #[test]
    fn set_touches_only_its_line_and_keeps_export() {
        let mut doc = EnvDoc::parse(SAMPLE);
        assert!(doc.set("API_KEY", "plain"));
        assert!(doc.set("PORT", "3000"), "same value is still a hit");
        assert!(!doc.set("NOPE", "x"));
        let out = doc.render();
        let changed: Vec<&str> = out.lines().filter(|l| l.contains("API_KEY")).collect();
        assert_eq!(changed, vec!["export API_KEY=plain"]);
        // Everything else is untouched, including the inline comment on SPACED.
        assert!(out.contains("SPACED = value with spaces   # note"));
        assert!(out.contains("PORT=3000\n"));
    }

    #[test]
    fn upsert_appends_and_remove_keeps_neighbours() {
        let mut doc = EnvDoc::parse("A=1\n# c\nB=2\n");
        doc.upsert("C", "needs # quoting");
        assert_eq!(doc.render(), "A=1\n# c\nB=2\nC=\"needs # quoting\"\n");
        assert!(doc.remove("B"));
        assert!(!doc.remove("B"));
        assert_eq!(doc.render(), "A=1\n# c\nC=\"needs # quoting\"\n");
    }

    #[test]
    fn to_vars_attaches_comment_blocks_and_required() {
        let vars = EnvDoc::parse(SAMPLE).to_vars();
        let port = &vars[0];
        assert_eq!(port.key, "PORT");
        assert_eq!(
            port.comment.as_deref(),
            Some("# --- server ---\n# The port the API listens on (required)")
        );
        assert!(port.required);
        assert_eq!(port.position, 0);
        let db = &vars[1];
        assert_eq!(db.comment.as_deref(), Some("# db"));
        assert!(!db.required);
        let api = &vars[2];
        assert!(api.secret);
        assert_eq!(
            api.comment, None,
            "no blank line, but DATABASE_URL consumed the block"
        );
        assert_eq!(vars.last().unwrap().key, "EMPTY");
        assert_eq!(
            vars.last().unwrap().comment.as_deref(),
            Some("# MODELS_CONFIG=./models.toml"),
            "the invalid line broke the earlier block; the commented-out key above EMPTY travels with it"
        );
    }

    #[test]
    fn render_vars_reproduces_the_sample_shape() {
        let vars = EnvDoc::parse("# a\nA=1\n\n# b\n# more\nB=x y\nC=\n").to_vars();
        assert_eq!(render_vars(&vars), "# a\nA=1\n\n# b\n# more\nB=x y\nC=\n");
        // And it parses back to the same vars.
        assert_eq!(EnvDoc::parse(&render_vars(&vars)).to_vars(), vars);
    }

    #[test]
    fn secret_rule() {
        for k in [
            "API_KEY",
            "db_password",
            "GITHUB_TOKEN",
            "PRIVATE_KEY",
            "PG_DSN",
            "CONN_STR",
        ] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in [
            "PORT",
            "TOKEN_URL",
            "API_KEY_PATH",
            "TOKEN_ENDPOINT",
            "SECRET_NAME",
            "HOST",
        ] {
            assert!(!is_secret_key(k), "{k}");
        }
    }

    /// The wider name rule (4.2.0): names are the one automatic signal.
    #[test]
    fn secret_rule_catches_the_usual_give_aways_and_not_lookups() {
        for k in [
            "DB_PWD",
            "dbpwd",
            "CREDENTIALS",
            "GOOGLE_CREDENTIAL",
            "CLIENT_AUTH",
            "AUTH_HEADER",
            "BASIC_AUTH",
            "KEY",
            "ENCRYPTION_KEY",
            "SIGNING_KEY",
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "STRIPE_KEY",
            "API_TOKEN",
        ] {
            assert!(is_secret_key(k), "{k} is a secret");
        }
        for k in [
            "PORT",
            "PWD",
            "OLDPWD",
            "AUTHOR",
            "AUTHOR_EMAIL",
            "OAUTH_REDIRECT_URL",
            "AUTH_URL",
            "AUTH_ENABLED",
            "AUTH_MODE",
            "PORT_KEY",
            "CACHE_KEY_PREFIX",
            "PARTITION_KEY",
            "SORT_KEY",
            "PRIMARY_KEY",
            "PUBLIC_KEY",
            "KEYCLOAK_REALM",
            "MONKEY",
            "KEY_PREFIX",
            "SIGNING_KEY_PATH",
            "DATABASE_URL",
        ] {
            assert!(!is_secret_key(k), "{k} is plain");
        }
    }

    #[test]
    fn a_url_with_a_password_is_the_one_secret_value() {
        for v in [
            "postgres://app:fake-pw@db.example.test:5432/app",
            "redis://:fake-pw@cache.example.test:6379/0",
            "amqp://u:p@mq.example.test",
        ] {
            assert!(is_secret_value(v), "{v}");
            assert!(is_secret_pair("DATABASE_URL", v));
        }
        for v in [
            "postgres://db.example.test:5432/app",
            "postgres://app@db.example.test/app",
            "postgres://app:@db.example.test/app",
            "https://example.test/path?next=a:b@c",
            "user:pw@host",
            "8080",
            "",
        ] {
            assert!(!is_secret_value(v), "{v}");
        }
        assert!(!is_secret_pair(
            "REDIS_URL",
            "redis://cache.example.test:6379"
        ));
    }

    #[test]
    fn invalid_keys_and_unterminated_quotes_are_reported() {
        let doc = EnvDoc::parse("1BAD=x\nOK=\"open\nK='o\n");
        let errs = doc.errors();
        assert_eq!(errs.len(), 3);
        assert!(errs[0].1.contains("bad key"));
        assert!(errs[1].1.contains("unterminated"));
        assert_eq!(doc.keys(), Vec::<&str>::new());
    }

    #[test]
    fn dotenv_line_quotes_only_when_needed() {
        assert_eq!(dotenv_line("A", "plain"), "A=plain");
        assert_eq!(dotenv_line("A", ""), "A=");
        assert_eq!(dotenv_line("A", " lead"), "A=\" lead\"");
        assert_eq!(dotenv_line("A", "a\"b\\c\n"), "A=\"a\\\"b\\\\c\\n\"");
    }
}
