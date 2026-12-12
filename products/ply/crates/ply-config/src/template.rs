//! The commented config: every option Ply reads, at its default, in one
//! file compiled in (`crates/ply-config/config.toml`). Three things come
//! from it, so none can list fewer options than another:
//!
//! - a fresh install's `config.toml` ([`starter`], `ply config-template`),
//!   the template with the few lines a new user has always had live;
//! - `config.example.toml` beside the user's config ([`CONFIG_EXAMPLE`],
//!   `ply config-template --example`), rewritten by the window at start
//!   and by the installer when it differs ([`write_example`]); the user's
//!   own `config.toml` is never written for it;
//! - the tests that fail when the parser accepts a key the template does
//!   not name, or when a default in it is not the code's.
//!
//! The template's convention: a section header is live, every option is
//! `# key = <default>   # a few words`, and an example (a value that is
//! not a default: a chord, a profile, another provider) is indented after
//! the `#`. [`uncomment_defaults`] turns every default line live, which
//! must change nothing.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Every option Ply reads, each commented at its default.
pub const CONFIG_TEMPLATE: &str = include_str!("../config.toml");

/// The file beside `config.toml` that keeps [`CONFIG_EXAMPLE`].
pub const EXAMPLE_FILE: &str = "config.example.toml";

/// `config.example.toml`: the template under a header that says whose
/// file it is. A config written by an older Ply lacks the options added
/// since; this one always has them all.
pub const CONFIG_EXAMPLE: &str = concat!(
    "# config.example.toml: every option of this Ply, rewritten by Ply whenever its\n",
    "# template changes. Edits here are lost: copy what you want into config.toml beside it.\n",
    "\n",
    include_str!("../config.toml")
);

/// The lines a fresh install's `config.toml` has live, as
/// `(section, key, value)`: what the installer's starter set before the
/// template existed, kept so a new user gets what they always got. Only
/// lines that differ from the built-in default: the starter's other live
/// lines (font size, opacity, the ollama provider, …) were the defaults
/// spelled out, and stay commented here to the same effect.
pub const STARTER_CHOICES: &[(&str, &str, &str)] = &[
    // Every starter since 0.1.0 has set Dracula, while the built-in look
    // has been ply's own.
    ("theme", "preset", "\"dracula\""),
];

/// A fresh install's `config.toml`: the template with
/// [`STARTER_CHOICES`] live, each saying it is the starter's choice and
/// what the built-in default is.
pub fn starter() -> String {
    let mut out = String::with_capacity(CONFIG_TEMPLATE.len() + 128);
    let mut section = String::new();
    for line in CONFIG_TEMPLATE.lines() {
        if let Some(name) = header(line) {
            section = name.to_string();
        }
        let choice = default_line(line).and_then(|(key, _)| {
            STARTER_CHOICES
                .iter()
                .find(|(s, k, _)| *s == section && *k == key)
        });
        match choice {
            Some((_, key, value)) => out.push_str(&starter_line(line, key, value)),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// `# preset = "ply"     # words` → `preset = "dracula" # starter
/// choice; the built-in default is "ply". words`, the comment kept in
/// its column.
fn starter_line(line: &str, key: &str, value: &str) -> String {
    let body = line.trim_start().trim_start_matches('#').trim_start();
    let (assign, words) = match body.find(" #") {
        Some(i) => (&body[..i], body[i + 2..].trim()),
        None => (body, ""),
    };
    let default = assign.split_once('=').map_or("", |(_, v)| v.trim());
    let column = line.find(" #").map_or(0, |i| i + 1);
    let live = format!("{key} = {value}");
    let pad = column.saturating_sub(live.len()).max(1);
    let mut s = format!(
        "{live}{:pad$}# starter choice; the built-in default is {default}",
        ""
    );
    if !words.is_empty() {
        s.push_str(". ");
        s.push_str(words);
    }
    s
}

/// A table header (`[a.b]`, live or behind `#`, nothing after it but a
/// comment): its name. Prose that opens with a bracket is not one.
fn header(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let t = t.strip_prefix('#').unwrap_or(t).trim_start();
    let rest = t.strip_prefix('[')?;
    let rest = rest.strip_prefix('[').unwrap_or(rest);
    let end = rest.find(']')?;
    let name = &rest[..end];
    let after = rest[end..].trim_start_matches(']').trim_start();
    let ok = !name.is_empty()
        && name.chars().all(|c| is_key_char(c) || ".\"*".contains(c))
        && (after.is_empty() || after.starts_with('#'));
    ok.then_some(name)
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// `key = …` at the start of `t`: the key.
fn assignment(t: &str) -> Option<&str> {
    let n = t.chars().take_while(|&c| is_key_char(c)).count();
    (n > 0 && t[n..].trim_start().starts_with('=')).then(|| &t[..n])
}

/// A default line, `# key = value …` with one space after the `#`: its
/// key and the text after the `#`. Examples (indented after the `#`) and
/// prose are not.
fn default_line(line: &str) -> Option<(&str, &str)> {
    let body = line.strip_prefix("# ")?;
    if body.starts_with(char::is_whitespace) {
        return None;
    }
    assignment(body).map(|k| (k, body))
}

/// The template with every default line and commented header made live,
/// examples and prose left behind `#`. Parsed, it must be the defaults.
pub fn uncomment_defaults(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let live = line
            .strip_prefix("# ")
            .filter(|b| !b.starts_with(char::is_whitespace))
            .filter(|b| default_line(line).is_some() || header(b).is_some());
        out.push_str(live.unwrap_or(line));
        out.push('\n');
    }
    out
}

/// What a template names: every `key = …` line, live, default or
/// example, as `(section, key)`, and every table header, live or behind
/// `#`.
#[derive(Debug, Default)]
pub struct Mentions {
    pub keys: Vec<(String, String)>,
    pub headers: Vec<String>,
}

impl Mentions {
    pub fn of(text: &str) -> Self {
        let mut m = Mentions::default();
        let mut section = String::new();
        for line in text.lines() {
            if let Some(name) = header(line) {
                section = name.to_string();
                m.headers.push(section.clone());
                continue;
            }
            let t = line.trim_start();
            let t = t.strip_prefix('#').unwrap_or(t).trim_start();
            if let Some(key) = assignment(t) {
                m.keys.push((section.clone(), key.to_string()));
            }
        }
        m
    }

    /// `key` is a line in `section`, or `section.key` heads a table (or
    /// tables under it: `[ai.providers.claude]` names `providers`).
    pub fn names(&self, section: &str, key: &str) -> bool {
        let dotted = format!("{section}.{key}");
        self.keys.iter().any(|(s, k)| s == section && k == key)
            || self
                .headers
                .iter()
                .any(|h| *h == dotted || h.starts_with(&format!("{dotted}.")))
    }
}

/// The field names serde hands the deserializer for `T`, a
/// `#[derive(Deserialize)]` struct: what its parser accepts, so a field
/// added to the struct is in the list without anyone adding it. For the
/// coverage tests (this crate's and ply-ai's).
pub fn serde_fields<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
    #[derive(Debug)]
    struct Stop;
    impl std::fmt::Display for Stop {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("stop")
        }
    }
    impl std::error::Error for Stop {}
    impl serde::de::Error for Stop {
        fn custom<M: std::fmt::Display>(_: M) -> Self {
            Stop
        }
    }
    struct Grab<'a>(&'a mut &'static [&'static str]);
    impl<'de> serde::Deserializer<'de> for Grab<'_> {
        type Error = Stop;
        fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
            Err(Stop)
        }
        fn deserialize_struct<V: serde::de::Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Stop> {
            *self.0 = fields;
            Err(Stop)
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map enum identifier ignored_any
        }
    }
    let mut fields: &'static [&'static str] = &[];
    let _ = T::deserialize(Grab(&mut fields));
    fields
}

/// Where [`write_example`] puts the example for the config at `config`.
pub fn example_path(config: &Path) -> PathBuf {
    config
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .join(EXAMPLE_FILE)
}

/// Write [`CONFIG_EXAMPLE`] beside the config at `config` when the file
/// there is missing or differs; `Ok(true)` when it wrote. The config is
/// never opened for writing: an example path that is the config
/// (`PLY_CONFIG` naming a `config.example.toml`, or a link to it) is
/// refused. The text goes to a new 0600 temporary file (never one already
/// there, so a planted link is not written through) renamed over the old
/// example, so a link at the example's path is replaced, not followed.
pub fn write_example(config: &Path) -> std::io::Result<bool> {
    let path = example_path(config);
    let same = |a: &Path, b: &Path| {
        a == b
            || matches!(
                (std::fs::canonicalize(a), std::fs::canonicalize(b)),
                (Ok(x), Ok(y)) if x == y
            )
    };
    if same(&path, config) {
        return Err(std::io::Error::other(format!(
            "{} is the config itself; not written",
            path.display()
        )));
    }
    if std::fs::read(&path).ok().as_deref() == Some(CONFIG_EXAMPLE.as_bytes()) {
        return Ok(false);
    }
    // Ply's folder, when nothing has made it yet: new, so owner-only. An
    // existing folder's mode is the user's.
    if let Some(dir) = path.parent()
        && !dir.exists()
    {
        crate::private::create_dir(dir)?;
    }
    let tmp = path.with_file_name(format!(".{EXAMPLE_FILE}.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(CONFIG_EXAMPLE.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| true)
}

/// [`write_example`], said in the log and otherwise ignored: an example
/// that cannot be written costs nothing but the example.
pub fn refresh_example(config: &Path) {
    match write_example(config) {
        Ok(true) => tracing::info!("wrote {}", example_path(config).display()),
        Ok(false) => {}
        Err(e) => tracing::warn!(
            "{}: {e}; the example config is not updated",
            example_path(config).display()
        ),
    }
}

#[cfg(test)]
mod tests;
