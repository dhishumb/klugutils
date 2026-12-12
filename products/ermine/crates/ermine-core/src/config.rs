//! Configuration values and the setting store (defaults, user overrides, per-pattern
//! overrides). Setting names and types are qutebrowser's (`settings.rs`).

use std::fmt;

/// A configuration value. Mirrors TOML/YAML scalars and containers; `Null` is qutebrowser's
/// `None` for settings with `none_ok`.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Value>),
    Dict(Vec<(String, Value)>),
}

impl Value {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) if f.fract() == 0.0 => Some(*f as i64),
            _ => None,
        }
    }
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }
    pub fn as_dict(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }
    /// Dict lookup by key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_dict()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
}

impl fmt::Display for Value {
    /// qutebrowser-style rendering, as `:set` shows it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) => write!(f, "{x}"),
            Value::Str(s) => write!(f, "{s}"),
            Value::List(l) => {
                write!(f, "[")?;
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    match v {
                        Value::Str(s) => write!(f, "{s:?}")?,
                        other => write!(f, "{other}")?,
                    }
                }
                write!(f, "]")
            }
            Value::Dict(d) => {
                write!(f, "{{")?;
                for (i, (k, v)) in d.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    match v {
                        Value::Str(s) => write!(f, "{k:?}: {s:?}")?,
                        other => write!(f, "{k:?}: {other}")?,
                    }
                }
                write!(f, "}}")
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The setting store.

use crate::settings::{SETTINGS, SettingSpec, default_value};
use crate::urlmatch::UrlPattern;
use std::collections::BTreeMap;

pub fn spec(name: &str) -> Option<&'static SettingSpec> {
    SETTINGS.iter().find(|s| s.name == name)
}

/// The error for a setting name that does not exist: the 1.0.0 message for a removed
/// name (`removed::REMOVED`), else `NoSuchSetting`.
pub fn no_such_setting(name: &str) -> ConfigError {
    match crate::removed::setting(name) {
        Some(msg) => ConfigError::Removed(msg),
        None => ConfigError::NoSuchSetting(name.into()),
    }
}

/// Values qutebrowser allows that Ermine does not implement, `(setting, value, why)`:
/// setting one is refused with the sentence, so the old value stays in effect.
/// The `config.toml` Ermine writes when there is none: every line commented out, so it
/// changes nothing until the user uncomments one (`config_template.toml`).
pub const CONFIG_TEMPLATE: &str = include_str!("config_template.toml");

/// The one-line `config.toml` Ermine wrote before 1.8.0; it is replaced by
/// [`CONFIG_TEMPLATE`], since it holds nothing of the user's.
pub const OLD_CONFIG_HEADER: &str =
    "# Ermine configuration. Setting names follow qutebrowser; see README.md.\n";

/// Whether `config.toml` holding `text` should become [`CONFIG_TEMPLATE`]: it is missing
/// (`None`), empty, or Ermine's old one-line header.
pub fn wants_template(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.trim().is_empty() || t == OLD_CONFIG_HEADER)
}

/// [`CONFIG_TEMPLATE`] as Ermine writes it: the plugin lines name the installed plugins,
/// `{plugins}` the bundle's plugin directory and `{bin}` the one holding the executables
/// (`Ermine.app/Contents/Resources/plugins` and `Ermine.app/Contents/MacOS` on macOS,
/// `plugins/` and the bundle directory on Linux). A directory that a `startup` line
/// would split (spaces, quotes) is quoted for it.
pub fn config_template(plugins: &str, bin: &str) -> String {
    CONFIG_TEMPLATE
        .replace("{plugins}", &startup_word(plugins))
        .replace("{bin}", &startup_word(bin))
}

/// `config.example.toml`: under a header that says what the file is, [`config_template`]
/// and then every setting at its default (`reference::settings_reference`, generated from
/// the settings table, so a new setting is listed without anyone writing it here).
pub fn config_example(plugins: &str, bin: &str) -> String {
    format!(
        "# config.example.toml: every setting Ermine accepts. Ermine rewrites this file at\n\
         # every start when it changes and never reads it; copy the lines you want into\n\
         # config.toml.\n\
         #\n\
         # First the config.toml this Ermine writes for a new user (the settings most worth\n\
         # knowing, plugins, search engines, keys, per-site settings), then every setting at\n\
         # its default with a line about it, grouped by section (\"Every setting\" below).\n\
         #\n{}\n{}",
        config_template(plugins, bin),
        crate::reference::settings_reference()
    )
}

/// The line that starts the template's plugin section; a `config.toml` that has it already
/// shows the plugins.
pub const PLUGIN_SECTION_MARKER: &str = "# --- Plugins ";

/// What [`offer_plugin_section`] decided for an existing `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginOffer {
    /// The file with the plugin section inserted.
    Insert(String),
    /// Nothing to do, now or later: the section is there, or plugins are configured
    /// already (a `startup` key, an `extras.enabled` line).
    Settled,
    /// The file does not parse; it is left alone and the offer stands for a later start.
    Unparsable,
}

/// [`config_template`]'s `# --- Plugins` section as it would be inserted into an existing
/// `config.toml` (1.14.1): every line a comment, under a note that Ermine added it once.
pub fn plugin_section(plugins: &str, bin: &str) -> String {
    let template = config_template(plugins, bin);
    let mut lines = template
        .lines()
        .skip_while(|l| !l.starts_with(PLUGIN_SECTION_MARKER));
    let mut out = String::new();
    if let Some(header) = lines.next() {
        out.push_str(header);
        out.push('\n');
    }
    out.push_str(
        "# (Added once by Ermine 1.14.1, every line commented out: delete it if you like, it\n\
         # does not come back. config.example.toml next to this file has every setting.)\n",
    );
    let body: Vec<&str> = lines.take_while(|l| !l.starts_with("# --- ")).collect();
    let end = body
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(0, |i| i + 1);
    for l in &body[..end] {
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// Whether an existing `config.toml` (`text`) should get the template's plugin section,
/// so a user who wrote their own file before 1.13.0 sees the bundled plugins and how to
/// turn them on. Only inserts, never changes a byte of the user's text: the section goes
/// above the first table header (`[...]`/`[[...]]` outside any multi-line value), where a
/// `startup = [...]` the user uncomments is still a top-level key, together with the
/// comment lines right above that header; with no table it is appended. A blank line
/// separates it from what is around it. The result parses to the same TOML as `text`
/// (checked: anything else leaves the file alone). The caller records that the offer was
/// made, so deleting the section keeps it deleted.
pub fn offer_plugin_section(text: &str, plugins: &str, bin: &str) -> PluginOffer {
    let Ok(doc) = toml::from_str::<toml::Table>(text) else {
        return PluginOffer::Unparsable;
    };
    let extras_table = doc
        .get("extras")
        .and_then(|e| e.as_table())
        .is_some_and(|t| t.contains_key("enabled"));
    if text.lines().any(|l| l.starts_with(PLUGIN_SECTION_MARKER))
        || text.contains("extras.enabled")
        || extras_table
        || doc.contains_key("startup")
    {
        return PluginOffer::Settled;
    }
    let at = top_level_end(text);
    let mut out = String::with_capacity(text.len() + 2048);
    out.push_str(&text[..at]);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(&plugin_section(plugins, bin));
    if at < text.len() {
        out.push('\n');
        out.push_str(&text[at..]);
    }
    match toml::from_str::<toml::Table>(&out) {
        Ok(after) if after == doc => PluginOffer::Insert(out),
        _ => PluginOffer::Unparsable,
    }
}

/// The byte offset where `text`'s top-level keys end: the start of the first table header
/// line, or of the comment lines directly above it, else `text.len()`. A line counts as a
/// header when it starts (after spaces) with `[` outside a multi-line string, array or
/// inline table. If the scan loses track (an unterminated string), the first line starting
/// with `[` in column 0.
fn top_level_end(text: &str) -> usize {
    #[derive(PartialEq)]
    enum In {
        Top,
        Basic3,
        Literal3,
    }
    let mut state = In::Top;
    let mut depth = 0usize;
    // (offset, the line starts at top level, is a comment line)
    let mut seen: Vec<(usize, bool, bool)> = Vec::new();
    let mut offset = 0;
    let mut header = None;
    for line in text.split_inclusive('\n') {
        let top = state == In::Top && depth == 0;
        let trimmed = line.trim_start();
        if top && trimmed.starts_with('[') {
            header = Some(seen.len());
            seen.push((offset, top, false));
            break;
        }
        seen.push((offset, top, trimmed.starts_with('#')));
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match state {
                In::Basic3 => {
                    if b[i] == b'\\' {
                        i += 1;
                    } else if b[i..].starts_with(b"\"\"\"") {
                        state = In::Top;
                        i += 2;
                    }
                }
                In::Literal3 => {
                    if b[i..].starts_with(b"'''") {
                        state = In::Top;
                        i += 2;
                    }
                }
                In::Top => match b[i] {
                    b'#' => break,
                    b'"' if b[i..].starts_with(b"\"\"\"") => {
                        state = In::Basic3;
                        i += 2;
                    }
                    b'\'' if b[i..].starts_with(b"'''") => {
                        state = In::Literal3;
                        i += 2;
                    }
                    b'"' => {
                        i += 1;
                        while i < b.len() && b[i] != b'"' {
                            if b[i] == b'\\' {
                                i += 1;
                            }
                            i += 1;
                        }
                    }
                    b'\'' => {
                        i += 1;
                        while i < b.len() && b[i] != b'\'' {
                            i += 1;
                        }
                    }
                    b'[' | b'{' => depth += 1,
                    b']' | b'}' => depth = depth.saturating_sub(1),
                    _ => {}
                },
            }
            i += 1;
        }
        offset += line.len();
    }
    let Some(h) = header else {
        if state == In::Top && depth == 0 {
            return text.len();
        }
        // Lost track: the first `[` in column 0, else the end.
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if line.starts_with('[') {
                return offset;
            }
            offset += line.len();
        }
        return text.len();
    };
    let mut start = h;
    while start > 0 && seen[start - 1].1 && seen[start - 1].2 {
        start -= 1;
    }
    seen[start].0
}

/// `path` as part of a word in a `startup` entry (split like a shell line, inside a TOML
/// basic string): as it is when it has no character either would take, else single-quoted
/// for the split and escaped for TOML.
fn startup_word(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+@:,%".contains(c);
    if path.chars().all(plain) {
        return path.to_string();
    }
    format!("'{}'", path.replace('\'', "'\\''"))
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// The `extras.toml` Ermine writes when there is none: the bundled `ermine-extras`'
/// settings, each commented out at its default (`extras_template.toml`; ermine-extras
/// tests that it parses as its defaults).
pub const EXTRAS_TEMPLATE: &str = include_str!("extras_template.toml");

pub const UNSUPPORTED_VALUES: &[(&str, &str, &str)] = &[
    (
        "tabs.position",
        "left",
        "vertical tab bars (left, right) are not supported; use top or bottom",
    ),
    (
        "tabs.position",
        "right",
        "vertical tab bars (left, right) are not supported; use top or bottom",
    ),
];

/// Why `value` cannot be used for `name`, `None` when it can.
pub fn unsupported(name: &str, value: &Value) -> Option<&'static str> {
    let Value::Str(v) = value else {
        return None;
    };
    UNSUPPORTED_VALUES
        .iter()
        .find(|(n, val, _)| *n == name && val == v)
        .map(|(_, _, why)| *why)
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConfigError {
    NoSuchSetting(String),
    /// A setting 1.0.0 removed (`removed::REMOVED`): the message says what to use instead.
    Removed(String),
    Invalid {
        name: String,
        msg: String,
    },
    NoPatternSupport(String),
    Parse(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::NoSuchSetting(n) => write!(f, "No option '{n}'"),
            ConfigError::Removed(msg) => f.write_str(msg),
            ConfigError::Invalid { name, msg } => write!(f, "Invalid value for {name}: {msg}"),
            ConfigError::NoPatternSupport(n) => {
                write!(f, "{n} does not support URL patterns")
            }
            ConfigError::Parse(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// A problem `Config::load_toml` found in a file; the rest of the file still applies.
#[derive(Debug, Clone, PartialEq)]
pub enum LoadWarning {
    /// A setting 1.0.0 removed (`removed::REMOVED`), skipped: the message says what to use
    /// instead.
    Removed(String),
    /// No such setting.
    Unknown(String),
    /// A value, pattern or table that could not be used.
    Invalid(String),
}

impl fmt::Display for LoadWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadWarning::Removed(msg) => f.write_str(msg),
            LoadWarning::Unknown(name) => write!(f, "No option '{name}'"),
            LoadWarning::Invalid(msg) => f.write_str(msg),
        }
    }
}

impl From<ConfigError> for LoadWarning {
    fn from(e: ConfigError) -> Self {
        match e {
            ConfigError::NoSuchSetting(name) => LoadWarning::Unknown(name),
            ConfigError::Removed(msg) => LoadWarning::Removed(msg),
            other => LoadWarning::Invalid(other.to_string()),
        }
    }
}

/// Where a value came from, which decides what `persistent_toml` writes back: only `Auto`
/// (`:set`, `:bind`) is written to `autoconfig.toml`; `File` is what the user keeps in
/// `config.toml`; `Temp` lives until quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    File,
    Auto,
    Temp,
}

/// Layered settings: defaults, `config.toml` values, `autoconfig.toml` values (`:set`),
/// temporary overrides (`:set -t`), and per-URL-pattern overrides in the same layers.
/// Lookup order is temp, auto, file, default. `generation` bumps on every change so the
/// shell can re-apply what it caches.
#[derive(Debug, Default, Clone)]
pub struct Config {
    file: BTreeMap<String, Value>,
    auto: BTreeMap<String, Value>,
    temp: BTreeMap<String, Value>,
    patterns: Vec<(UrlPattern, Scope, BTreeMap<String, Value>)>,
    /// `startup = [...]` from config.toml: commands to run once the first window exists.
    pub startup: Vec<String>,
    pub generation: u64,
}

impl Config {
    pub fn new() -> Self {
        Self::default()
    }

    /// The global value the user set (`:set -t`, then `:set`, then config.toml), `None`
    /// while the default applies. Themes paint only what this leaves unset.
    pub fn user_value(&self, name: &str) -> Option<&Value> {
        self.temp
            .get(name)
            .or_else(|| self.auto.get(name))
            .or_else(|| self.file.get(name))
    }

    /// The temporary override (`:set -t`) of `name`, if any.
    pub fn temp_value(&self, name: &str) -> Option<&Value> {
        self.temp.get(name)
    }

    /// The effective global value (temp, then `:set`, then config.toml, then default).
    pub fn get(&self, name: &str) -> Value {
        self.temp
            .get(name)
            .or_else(|| self.auto.get(name))
            .or_else(|| self.file.get(name))
            .cloned()
            .or_else(|| default_value(name))
            .unwrap_or(Value::Null)
    }

    /// The value in effect for `url`: the last matching pattern override wins, else `get`.
    pub fn get_for(&self, name: &str, url: Option<&str>) -> Value {
        if let Some(url) = url.and_then(|u| url::Url::parse(u).ok()) {
            // Later patterns win within a layer; temp beats auto beats file.
            for scope in [Scope::Temp, Scope::Auto, Scope::File] {
                for (pat, sc, values) in self.patterns.iter().rev() {
                    if *sc == scope
                        && let Some(v) = values.get(name)
                        && pat.matches(&url)
                    {
                        return v.clone();
                    }
                }
            }
        }
        self.get(name)
    }

    /// The value explicitly set for exactly this pattern (any layer), else the global value.
    pub fn get_pattern(&self, name: &str, pattern: &UrlPattern) -> Value {
        for scope in [Scope::Temp, Scope::Auto, Scope::File] {
            for (pat, sc, values) in self.patterns.iter().rev() {
                if *sc == scope
                    && pat == pattern
                    && let Some(v) = values.get(name)
                {
                    return v.clone();
                }
            }
        }
        self.get(name)
    }

    /// Every pattern that sets `name` in some layer, once each in the order first set,
    /// with its value as `get_pattern` reads it (temp beats auto beats file).
    pub fn pattern_values(&self, name: &str) -> Vec<(UrlPattern, Value)> {
        let mut out: Vec<(UrlPattern, Value)> = Vec::new();
        for (pat, _, values) in &self.patterns {
            if values.contains_key(name) && !out.iter().any(|(p, _)| p == pat) {
                out.push((pat.clone(), self.get_pattern(name, pat)));
            }
        }
        out
    }

    /// Every pattern override of `name` in the order `get_for` tries them (temp, auto,
    /// file; later patterns first within a layer): the first that matches a URL decides.
    /// For code that matches elsewhere (the fingerprinting script matches in the page).
    pub fn pattern_rules(&self, name: &str) -> Vec<(UrlPattern, Value)> {
        let mut out = Vec::new();
        for scope in [Scope::Temp, Scope::Auto, Scope::File] {
            for (pat, sc, values) in self.patterns.iter().rev() {
                if *sc == scope
                    && let Some(v) = values.get(name)
                {
                    out.push((pat.clone(), v.clone()));
                }
            }
        }
        out
    }

    /// `aliases` as (alias, command) pairs.
    pub fn get_aliases(&self) -> Vec<(String, String)> {
        match self.get("aliases") {
            Value::Dict(d) => d
                .into_iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k, v.to_string())))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn get_bool(&self, name: &str) -> bool {
        self.get(name).as_bool().unwrap_or(false)
    }
    pub fn get_int(&self, name: &str) -> i64 {
        self.get(name).as_int().unwrap_or(0)
    }
    pub fn get_string(&self, name: &str) -> String {
        self.get(name).as_str().unwrap_or("").to_string()
    }
    pub fn get_str_list(&self, name: &str) -> Vec<String> {
        match self.get(name) {
            Value::List(l) => l
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            Value::Str(s) => vec![s],
            _ => Vec::new(),
        }
    }

    /// Whether a non-default value is set anywhere (global or pattern).
    pub fn is_customized(&self, name: &str) -> bool {
        self.file.contains_key(name)
            || self.auto.contains_key(name)
            || self.temp.contains_key(name)
            || self.patterns.iter().any(|(_, _, v)| v.contains_key(name))
    }

    /// Set a validated value. `pattern` scopes it to matching URLs; `scope` says which layer
    /// it lands in (only `Auto` is written back to `autoconfig.toml`).
    pub fn set(
        &mut self,
        name: &str,
        value: Value,
        pattern: Option<&UrlPattern>,
        scope: Scope,
    ) -> Result<(), ConfigError> {
        let spec = spec(name).ok_or_else(|| no_such_setting(name))?;
        // TOML has no null; `persistent_toml` writes qutebrowser's None as the string "null".
        let value = match value {
            Value::Str(s) if s == "null" && spec.none_ok => Value::Null,
            other => other,
        };
        validate(spec, &value).map_err(|msg| ConfigError::Invalid {
            name: name.into(),
            msg,
        })?;
        if let Some(why) = unsupported(name, &value) {
            return Err(ConfigError::Invalid {
                name: name.into(),
                msg: why.into(),
            });
        }
        match pattern {
            Some(pat) => {
                if !spec.supports_pattern {
                    return Err(ConfigError::NoPatternSupport(name.into()));
                }
                match self
                    .patterns
                    .iter_mut()
                    .find(|(p, sc, _)| p == pat && *sc == scope)
                {
                    Some((_, _, values)) => {
                        values.insert(name.into(), value);
                    }
                    None => {
                        let mut values = BTreeMap::new();
                        values.insert(name.to_string(), value);
                        self.patterns.push((pat.clone(), scope, values));
                    }
                }
            }
            None => {
                let layer = match scope {
                    Scope::File => &mut self.file,
                    Scope::Auto => &mut self.auto,
                    Scope::Temp => &mut self.temp,
                };
                layer.insert(name.into(), value);
                if scope == Scope::Auto {
                    // A persistent `:set` supersedes a lingering `:set -t`.
                    self.temp.remove(name);
                }
            }
        }
        self.generation += 1;
        Ok(())
    }

    /// Parse `text` the way `:set` does and set it. Returns the stored value.
    pub fn set_str(
        &mut self,
        name: &str,
        text: &str,
        pattern: Option<&UrlPattern>,
        scope: Scope,
    ) -> Result<Value, ConfigError> {
        let spec = spec(name).ok_or_else(|| no_such_setting(name))?;
        let value = parse_value(spec, text).map_err(|msg| ConfigError::Invalid {
            name: name.into(),
            msg,
        })?;
        self.set(name, value.clone(), pattern, scope)?;
        Ok(value)
    }

    /// Remove runtime overrides (`:set`, `:set -t`) so the config.toml value or the default
    /// applies again; config.toml values themselves are never touched (edit the file).
    /// With `Scope::Temp` only the temporary override goes.
    pub fn unset(&mut self, name: &str, pattern: Option<&UrlPattern>, scope: Scope) -> bool {
        let mut removed = false;
        let scopes: &[Scope] = if scope == Scope::Temp {
            &[Scope::Temp]
        } else {
            &[Scope::Temp, Scope::Auto]
        };
        for sc in scopes {
            removed |= match pattern {
                Some(pat) => self
                    .patterns
                    .iter_mut()
                    .find(|(p, s, _)| p == pat && s == sc)
                    .is_some_and(|(_, _, v)| v.remove(name).is_some()),
                None => match sc {
                    Scope::Temp => self.temp.remove(name).is_some(),
                    _ => self.auto.remove(name).is_some(),
                },
            };
        }
        self.patterns.retain(|(_, _, v)| !v.is_empty());
        if removed {
            self.generation += 1;
        }
        removed
    }

    /// `:config-cycle`: step to the next of `values` after the current one (wrapping).
    pub fn cycle(
        &mut self,
        name: &str,
        values: &[&str],
        pattern: Option<&UrlPattern>,
        scope: Scope,
    ) -> Result<Value, ConfigError> {
        let spec = spec(name).ok_or_else(|| ConfigError::NoSuchSetting(name.into()))?;
        let parsed: Vec<Value> = values
            .iter()
            .map(|t| {
                parse_value(spec, t).map_err(|msg| ConfigError::Invalid {
                    name: name.into(),
                    msg,
                })
            })
            .collect::<Result<_, _>>()?;
        let current = self.get(name);
        let idx = parsed.iter().position(|v| *v == current);
        let next = match idx {
            Some(i) => parsed[(i + 1) % parsed.len()].clone(),
            None => parsed[0].clone(),
        };
        self.set(name, next.clone(), pattern, scope)?;
        Ok(next)
    }

    /// Load a TOML document into `scope` (`File` for config.toml, `Auto` for
    /// autoconfig.toml). Returns warnings for unknown keys and bad values; the rest of the
    /// file is still applied.
    pub fn load_toml(&mut self, text: &str, scope: Scope) -> Result<Vec<String>, ConfigError> {
        Ok(self
            .load_toml_report(text, scope)?
            .iter()
            .map(LoadWarning::to_string)
            .collect())
    }

    /// `load_toml` with the warnings typed, for `ermine --check-config` (`crate::check`).
    pub fn load_toml_report(
        &mut self,
        text: &str,
        scope: Scope,
    ) -> Result<Vec<LoadWarning>, ConfigError> {
        let doc: toml::Table =
            toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let mut warnings = Vec::new();
        for (key, value) in doc {
            match (key.as_str(), value) {
                ("startup", toml::Value::Array(items)) => {
                    self.startup = items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect();
                }
                ("startup", other) => {
                    warnings.push(LoadWarning::Invalid(format!(
                        "startup: expected a list, got {}",
                        other.type_str()
                    )));
                }
                ("pattern", toml::Value::Array(items)) => {
                    for item in items {
                        let Some(table) = item.as_table() else {
                            warnings.push(LoadWarning::Invalid("pattern: expected a table".into()));
                            continue;
                        };
                        let Some(m) = table.get("match").and_then(|m| m.as_str()) else {
                            warnings.push(LoadWarning::Invalid("pattern: missing `match`".into()));
                            continue;
                        };
                        let pat = match UrlPattern::parse(m) {
                            Ok(p) => p,
                            Err(e) => {
                                warnings.push(LoadWarning::Invalid(format!("pattern {m:?}: {e}")));
                                continue;
                            }
                        };
                        let mut flat = Vec::new();
                        for (k, v) in table {
                            if k != "match" {
                                flatten(k, v.clone(), &mut flat, &mut warnings);
                            }
                        }
                        for (name, v) in flat {
                            if let Err(e) = self.set(&name, v, Some(&pat), scope) {
                                warnings.push(e.into());
                            }
                        }
                    }
                }
                ("bindings", toml::Value::Table(modes)) => {
                    // `[bindings.normal] "gg" = "scroll top"` is sugar for
                    // bindings.commands; the real settings under `bindings.*` pass through.
                    let layer = match scope {
                        Scope::File => &self.file,
                        Scope::Auto => &self.auto,
                        Scope::Temp => &self.temp,
                    };
                    let mut commands = match layer.get("bindings.commands") {
                        Some(Value::Dict(d)) => d.clone(),
                        _ => Vec::new(),
                    };
                    for (mode, table) in modes {
                        let full = format!("bindings.{mode}");
                        if spec(&full).is_some() {
                            let mut flat = Vec::new();
                            flatten(&full, table, &mut flat, &mut warnings);
                            for (name, v) in flat {
                                if let Err(e) = self.set(&name, v, None, scope) {
                                    warnings.push(e.into());
                                }
                            }
                            continue;
                        }
                        let Some(keys) = table.as_table() else {
                            warnings.push(LoadWarning::Invalid(format!(
                                "bindings.{mode}: expected a table"
                            )));
                            continue;
                        };
                        let mut entries = match commands.iter().find(|(m, _)| m == &mode) {
                            Some((_, Value::Dict(d))) => d.clone(),
                            _ => Vec::new(),
                        };
                        for (key, cmd) in keys {
                            let v = from_toml(cmd);
                            match entries.iter_mut().find(|(k, _)| k == key) {
                                Some(e) => e.1 = v,
                                None => entries.push((key.clone(), v)),
                            }
                        }
                        commands.retain(|(m, _)| m != &mode);
                        commands.push((mode, Value::Dict(entries)));
                    }
                    if let Err(e) =
                        self.set("bindings.commands", Value::Dict(commands), None, scope)
                    {
                        warnings.push(e.into());
                    }
                }
                (key, value) => {
                    let mut flat = Vec::new();
                    flatten(key, value, &mut flat, &mut warnings);
                    for (name, v) in flat {
                        if let Err(e) = self.set(&name, v, None, scope) {
                            warnings.push(e.into());
                        }
                    }
                }
            }
        }
        Ok(warnings)
    }

    /// The `:set`/`:bind` overrides as a TOML document (`autoconfig.toml`). config.toml
    /// values and temporary ones are not included.
    pub fn persistent_toml(&self) -> String {
        let mut doc = toml::Table::new();
        for (name, value) in &self.auto {
            doc.insert(name.clone(), to_toml(value));
        }
        let auto_patterns: Vec<_> = self
            .patterns
            .iter()
            .filter(|(_, sc, _)| *sc == Scope::Auto)
            .collect();
        if !auto_patterns.is_empty() {
            let mut arr = Vec::new();
            for (pat, _, values) in auto_patterns {
                let mut t = toml::Table::new();
                t.insert("match".into(), toml::Value::String(pat.to_string()));
                for (name, value) in values {
                    t.insert(name.clone(), to_toml(value));
                }
                arr.push(toml::Value::Table(t));
            }
            doc.insert("pattern".into(), toml::Value::Array(arr));
        }
        let mut out = String::from(
            "# Written by Ermine for :set / :bind. Edit config.toml for settings you keep by hand.\n",
        );
        out.push_str(&toml::to_string(&doc).unwrap_or_default());
        out
    }

    /// `bindings.commands` from every layer flattened to (mode, key, command) for the key
    /// parser; `:bind` entries override config.toml ones for the same key.
    pub fn user_bindings(&self) -> Vec<(String, String, String)> {
        // A later entry for the same (mode, key) replaces the earlier one and goes last;
        // the slot it leaves is skipped. Indexed, since a file may hold thousands.
        let mut out: Vec<Option<(String, String, String)>> = Vec::new();
        let mut at: std::collections::HashMap<(String, String), usize> = Default::default();
        for layer in [&self.file, &self.auto, &self.temp] {
            if let Some(Value::Dict(modes)) = layer.get("bindings.commands") {
                for (mode, keys) in modes {
                    if let Value::Dict(keys) = keys {
                        for (key, cmd) in keys {
                            // Null (or its TOML spelling "null") disables a default binding.
                            let cmd = match cmd.as_str() {
                                Some("null") | None => String::new(),
                                Some(c) => c.to_string(),
                            };
                            if let Some(i) = at.insert((mode.clone(), key.clone()), out.len()) {
                                out[i] = None;
                            }
                            out.push(Some((mode.clone(), key.clone(), cmd)));
                        }
                    }
                }
            }
        }
        out.into_iter().flatten().collect()
    }

    /// `:bind --default`: drop the `:bind` entry so the default (or config.toml) binding
    /// applies again.
    pub fn restore_binding(&mut self, mode: &str, key: &str) -> bool {
        let mut removed = false;
        for layer in [&mut self.auto, &mut self.temp] {
            if let Some(Value::Dict(modes)) = layer.get_mut("bindings.commands") {
                for (m, keys) in modes.iter_mut() {
                    if m == mode
                        && let Value::Dict(entries) = keys
                    {
                        let before = entries.len();
                        entries.retain(|(k, _)| k != key);
                        removed |= entries.len() != before;
                    }
                }
                // Keep autoconfig.toml tidy: no empty mode tables.
                modes.retain(|(_, keys)| !matches!(keys, Value::Dict(d) if d.is_empty()));
            }
            if matches!(layer.get("bindings.commands"), Some(Value::Dict(d)) if d.is_empty()) {
                layer.remove("bindings.commands");
            }
        }
        if removed {
            self.generation += 1;
        }
        removed
    }

    /// `:bind`: record a binding in `bindings.commands` (`:unbind` with `None`).
    pub fn bind(&mut self, mode: &str, key: &str, command: Option<&str>, scope: Scope) {
        let layer = match scope {
            Scope::File => &self.file,
            Scope::Auto => &self.auto,
            Scope::Temp => &self.temp,
        };
        let mut modes = match layer.get("bindings.commands") {
            Some(Value::Dict(d)) => d.clone(),
            _ => Vec::new(),
        };
        let mut entries = match modes.iter().find(|(m, _)| m == mode) {
            Some((_, Value::Dict(d))) => d.clone(),
            _ => Vec::new(),
        };
        entries.retain(|(k, _)| k != key);
        match command {
            Some(cmd) => entries.push((key.to_string(), Value::Str(cmd.to_string()))),
            // qutebrowser stores `None` to disable a default binding.
            None => entries.push((key.to_string(), Value::Null)),
        }
        modes.retain(|(m, _)| m != mode);
        modes.push((mode.to_string(), Value::Dict(entries)));
        let _ = self.set("bindings.commands", Value::Dict(modes), None, scope);
    }
}

/// Walk nested tables until a key path names a setting; that setting takes the remaining
/// table as its (dict) value.
fn flatten(
    prefix: &str,
    value: toml::Value,
    out: &mut Vec<(String, Value)>,
    warnings: &mut Vec<LoadWarning>,
) {
    if spec(prefix).is_some() {
        out.push((prefix.to_string(), from_toml(&value)));
        return;
    }
    match value {
        toml::Value::Table(t) => {
            for (k, v) in t {
                flatten(&format!("{prefix}.{k}"), v, out, warnings);
            }
        }
        // A removed name is skipped like an unknown one, with the message that says what
        // replaced it; the rest of the file still applies.
        _ => warnings.push(match crate::removed::setting(prefix) {
            Some(msg) => LoadWarning::Removed(msg),
            None => LoadWarning::Unknown(prefix.to_string()),
        }),
    }
}

pub fn from_toml(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::Str(s.clone()),
        toml::Value::Integer(i) => Value::Int(*i),
        toml::Value::Float(f) => Value::Float(*f),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(d) => Value::Str(d.to_string()),
        toml::Value::Array(a) => Value::List(a.iter().map(from_toml).collect()),
        toml::Value::Table(t) => {
            Value::Dict(t.iter().map(|(k, v)| (k.clone(), from_toml(v))).collect())
        }
    }
}

pub fn to_toml(v: &Value) -> toml::Value {
    match v {
        // TOML has no null; qutebrowser's None is written as the string "null" and read back.
        Value::Null => toml::Value::String("null".into()),
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Int(i) => toml::Value::Integer(*i),
        Value::Float(f) => toml::Value::Float(*f),
        Value::Str(s) => toml::Value::String(s.clone()),
        Value::List(l) => toml::Value::Array(l.iter().map(to_toml).collect()),
        Value::Dict(d) => {
            toml::Value::Table(d.iter().map(|(k, v)| (k.clone(), to_toml(v))).collect())
        }
    }
}

fn from_json(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => n
            .as_i64()
            .map(Value::Int)
            .unwrap_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0))),
        serde_json::Value::String(s) => Value::Str(s.clone()),
        serde_json::Value::Array(a) => Value::List(a.iter().map(from_json).collect()),
        serde_json::Value::Object(o) => {
            Value::Dict(o.iter().map(|(k, v)| (k.clone(), from_json(v))).collect())
        }
    }
}

/// Which family a qutebrowser type name belongs to, for parsing and validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Bool,
    BoolAsk,
    Int,
    Float,
    Perc,
    PercOrInt,
    Str,
    List,
    ListOrValue,
    FlagList,
    Dict,
    Padding,
}

fn family(spec: &SettingSpec) -> Family {
    match spec.ty {
        "Bool" => Family::Bool,
        "BoolAsk" => Family::BoolAsk,
        "Int" => Family::Int,
        "Float" => Family::Float,
        "Perc" => Family::Perc,
        "PercOrInt" => Family::PercOrInt,
        "List" | "ShellCommand" => Family::List,
        "ListOrValue" => Family::ListOrValue,
        "FlagList" => Family::FlagList,
        "Dict" => Family::Dict,
        "Padding" => Family::Padding,
        // ConfirmQuit and friends are FlagList/Dict subclasses in qutebrowser; the default's
        // shape says which.
        _ => match default_value(spec.name) {
            Some(Value::List(_)) => Family::FlagList,
            Some(Value::Dict(_)) => Family::Dict,
            _ => Family::Str,
        },
    }
}

/// Parse `:set`-style text for a setting: scalars as typed, lists/dicts as TOML or JSON.
pub fn parse_value(spec: &SettingSpec, text: &str) -> Result<Value, String> {
    let t = text.trim();
    if spec.none_ok && (t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("null")) {
        return Ok(Value::Null);
    }
    let value = match family(spec) {
        Family::Bool => Value::Bool(parse_bool(t)?),
        Family::BoolAsk => {
            if t.eq_ignore_ascii_case("ask") {
                Value::Str("ask".into())
            } else {
                Value::Bool(parse_bool(t)?)
            }
        }
        Family::Int => Value::Int(t.parse().map_err(|_| format!("{t:?} is not an integer"))?),
        Family::Float => Value::Float(t.parse().map_err(|_| format!("{t:?} is not a number"))?),
        Family::Perc => {
            if t.ends_with('%') {
                Value::Str(t.to_string())
            } else {
                Value::Int(
                    t.parse()
                        .map_err(|_| format!("{t:?} is not a percentage"))?,
                )
            }
        }
        Family::PercOrInt => {
            if t.ends_with('%') {
                Value::Str(t.to_string())
            } else {
                Value::Int(
                    t.parse()
                        .map_err(|_| format!("{t:?} is not an integer or percentage"))?,
                )
            }
        }
        Family::Str => Value::Str(t.to_string()),
        Family::List | Family::FlagList | Family::ListOrValue | Family::Dict | Family::Padding => {
            if t.starts_with('[') || t.starts_with('{') {
                parse_container(t)?
            } else if family(spec) == Family::ListOrValue {
                Value::Str(t.to_string())
            } else if family(spec) == Family::Dict || family(spec) == Family::Padding {
                return Err(format!("{t:?} is not a dict (use {{key = value}} or JSON)"));
            } else {
                // Bare comma-separated list of strings.
                Value::List(
                    t.split(',')
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::Str(s.to_string()))
                        .collect(),
                )
            }
        }
    };
    validate(spec, &value)?;
    Ok(value)
}

fn parse_bool(t: &str) -> Result<bool, String> {
    match t.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => Err(format!("{t:?} is not a boolean (true/false)")),
    }
}

fn parse_container(t: &str) -> Result<Value, String> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
        return Ok(from_json(&v));
    }
    let doc = format!("v = {t}");
    match toml::from_str::<toml::Table>(&doc) {
        Ok(table) => Ok(from_toml(&table["v"])),
        Err(e) => Err(format!("{t:?} is not valid JSON or TOML: {}", e.message())),
    }
}

/// Type-check a value against its spec (type family, allowed values, bounds).
pub fn validate(spec: &SettingSpec, value: &Value) -> Result<(), String> {
    if value.is_null() {
        return if spec.none_ok {
            Ok(())
        } else {
            Err("null is not allowed here".into())
        };
    }
    let check_num = |n: f64| -> Result<(), String> {
        if let Some(min) = spec.min
            && n < min
        {
            return Err(format!("{n} is below the minimum {min}"));
        }
        if let Some(max) = spec.max
            && n > max
        {
            return Err(format!("{n} is above the maximum {max}"));
        }
        Ok(())
    };
    let check_valid = |s: &str| -> Result<(), String> {
        if !spec.valid.is_empty() && !spec.valid.contains(&s) {
            return Err(format!("{s:?} is not one of {}", spec.valid.join(", ")));
        }
        Ok(())
    };
    let check_elem = |v: &Value| -> Result<(), String> {
        match (spec.elem, v) {
            ("Int", Value::Int(i)) => check_num(*i as f64),
            ("Int", other) => Err(format!("{other} is not an integer")),
            ("Bool", Value::Bool(_)) => Ok(()),
            ("Bool", other) => Err(format!("{other} is not a boolean")),
            ("Float", v) => v
                .as_float()
                .map(|_| ())
                .ok_or_else(|| format!("{v} is not a number")),
            ("Perc", Value::Str(s)) if s.ends_with('%') => Ok(()),
            ("Perc", Value::Int(i)) => check_num(*i as f64),
            ("Perc", other) => Err(format!("{other} is not a percentage")),
            (_, Value::Str(s)) => check_valid(s),
            (_, Value::Dict(_)) | (_, Value::List(_)) => Ok(()),
            (_, Value::Null) => Ok(()),
            (_, other) => Err(format!("{other} is not a string")),
        }
    };
    match family(spec) {
        Family::Bool => value
            .as_bool()
            .map(|_| ())
            .ok_or("expected true or false".into()),
        Family::BoolAsk => match value {
            Value::Bool(_) => Ok(()),
            Value::Str(s) if s == "ask" => Ok(()),
            _ => Err("expected true, false or ask".into()),
        },
        Family::Int => value
            .as_int()
            .ok_or("expected an integer".to_string())
            .and_then(|i| check_num(i as f64)),
        Family::Float => value
            .as_float()
            .ok_or("expected a number".to_string())
            .and_then(check_num),
        Family::Perc | Family::PercOrInt => match value {
            Value::Str(s) if s.ends_with('%') => s[..s.len() - 1]
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("{s:?} is not a percentage"))
                .and_then(check_num),
            Value::Int(i) => check_num(*i as f64),
            other => Err(format!("{other} is not a percentage")),
        },
        Family::Str => match value {
            Value::Str(s) => check_valid(s),
            other => Err(format!("expected a string, got {other}")),
        },
        Family::List | Family::FlagList => match value {
            Value::List(items) => items.iter().try_for_each(check_elem),
            other => Err(format!("expected a list, got {other}")),
        },
        Family::ListOrValue => match value {
            Value::List(items) => items.iter().try_for_each(check_elem),
            other => check_elem(other),
        },
        Family::Dict => match value {
            Value::Dict(items) => items.iter().try_for_each(|(_, v)| check_elem(v)),
            other => Err(format!("expected a dict, got {other}")),
        },
        Family::Padding => match value {
            Value::Dict(items) => {
                for side in ["top", "bottom", "left", "right"] {
                    match items.iter().find(|(k, _)| k == side) {
                        Some((_, Value::Int(i))) if *i >= 0 => {}
                        _ => return Err(format!("padding needs a non-negative integer {side}")),
                    }
                }
                Ok(())
            }
            other => Err(format!("expected a padding dict, got {other}")),
        },
    }
}

#[cfg(test)]
mod tests {

    /// The template's commented lines with the "# " taken off: what a user gets who
    /// uncomments everything (the comments after a value stay comments).
    fn template_uncommented() -> String {
        CONFIG_TEMPLATE
            .lines()
            .filter_map(|l| l.strip_prefix("# "))
            .filter(|l| {
                // `startup = [` spans lines: its entries and the closing `]`.
                l.trim_start().starts_with('"')
                    || l.starts_with('[')
                    || l.starts_with(']')
                    || l.split_once(" = ").is_some_and(|(k, _)| {
                        k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    })
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn config_template_changes_nothing_as_written() {
        let mut c = Config::new();
        assert_eq!(c.load_toml(CONFIG_TEMPLATE, Scope::File), Ok(vec![]));
        for name in ["window.fullscreen", "tabs.show", "content.cookies.accept"] {
            assert!(!c.is_customized(name), "{name}");
        }
    }

    #[test]
    fn config_template_lines_are_valid_settings() {
        let text = template_uncommented();
        assert!(text.contains("\"window.fullscreen\" = true"), "{text}");
        let mut c = Config::new();
        assert_eq!(c.load_toml(&text, Scope::File), Ok(vec![]), "{text}");
        assert!(c.get_bool("window.fullscreen"));
        assert_eq!(c.get_string("tabs.show"), "switching");
    }

    #[test]
    fn config_template_names_the_plugins() {
        let text = template_uncommented();
        let mut c = Config::new();
        assert_eq!(c.load_toml(&text, Scope::File), Ok(vec![]), "{text}");
        assert_eq!(
            c.startup,
            vec![
                "python3 {plugins}/python/tab_search.py",
                "python3 {plugins}/python/pass_fill.py",
                "node {plugins}/node/reader.js",
                "{bin}/ermine-example-tabs",
            ]
        );
        assert!(!c.get_bool("extras.enabled"));
        let mac = config_template(
            "/Applications/Ermine.app/Contents/Resources/plugins",
            "/Applications/Ermine.app/Contents/MacOS",
        );
        assert!(!mac.contains("{plugins}") && !mac.contains("{bin}"));
        assert!(mac.contains(
            "#   \"python3 /Applications/Ermine.app/Contents/Resources/plugins/python/tab_search.py\","
        ));
        assert!(
            mac.contains("#   \"/Applications/Ermine.app/Contents/MacOS/ermine-example-tabs\",")
        );
        let example = config_example("/p", "/b");
        assert!(example.starts_with("# config.example.toml"));
        assert!(example.contains(&config_template("/p", "/b")));
        assert!(example.ends_with(&crate::reference::settings_reference()));
    }

    /// A plugin directory with spaces or quotes still makes one word of the script's
    /// path, after TOML and the startup split.
    #[test]
    fn config_template_quotes_odd_plugin_dirs() {
        for dir in [
            "/Users/a b/Ermine.app",
            "/x/it's",
            "/x/a\"b",
            "/x/back\\slash",
        ] {
            let text: String = config_template(dir, dir)
                .lines()
                .filter_map(|l| l.strip_prefix("#   \"python3 "))
                .take(1)
                .map(|l| format!("startup = [\"python3 {l}]"))
                .collect();
            let mut c = Config::new();
            assert_eq!(c.load_toml(&text, Scope::File), Ok(vec![]), "{text}");
            let words = crate::split::split(&c.startup[0], false);
            assert_eq!(
                words,
                vec!["python3".to_string(), format!("{dir}/python/tab_search.py")],
                "{text}"
            );
        }
    }

    #[test]
    fn template_replaces_only_nothing_or_the_old_header() {
        assert!(wants_template(None));
        assert!(wants_template(Some("")));
        assert!(wants_template(Some(OLD_CONFIG_HEADER)));
        assert!(!wants_template(Some("# my notes\n")));
        assert!(!wants_template(Some("\"tabs.show\" = \"never\"\n")));
    }

    /// `config.toml` loaded as the shell loads it: the settings, patterns, startup lines
    /// and warnings, in a form two loads can be compared by.
    fn loaded(text: &str) -> String {
        let mut c = Config::new();
        let warnings = c.load_toml(text, Scope::File);
        format!("{warnings:?} {c:?}")
    }

    /// Inserts the section and checks what every insertion must hold: only inserted (the
    /// user's text is still there, in order, byte for byte), loads the same settings,
    /// the section appears once, and a second offer finds it settled.
    fn offer(text: &str) -> String {
        let PluginOffer::Insert(out) = offer_plugin_section(text, "/p", "/b") else {
            panic!("no insert into {text:?}");
        };
        let section = plugin_section("/p", "/b");
        let at = out.find(&section).expect("section inserted whole");
        // Around the section only newlines were added: at most a line end and a blank
        // line before it, a blank line after it.
        let (before, after) = (&out[..at], &out[at + section.len()..]);
        let after = after.strip_prefix('\n').unwrap_or(after);
        let user = format!("{before}{after}");
        assert!(
            [text.to_string(), format!("{text}\n"), format!("{text}\n\n")].contains(&user)
                || (text.len() < user.len() && {
                    // Inserted before a line: `before` got one blank line.
                    let cut = before.len() - 1;
                    format!("{}{}", &user[..cut], &user[cut + 1..]) == text
                }),
            "user text changed:\n{out}"
        );
        assert_eq!(loaded(&out), loaded(text), "{out}");
        assert_eq!(out.matches(PLUGIN_SECTION_MARKER).count(), 1, "{out}");
        assert_eq!(
            offer_plugin_section(&out, "/p", "/b"),
            PluginOffer::Settled,
            "{out}"
        );
        out
    }

    /// The inserted section with its `startup` lines and the tab_search entry
    /// uncommented, as the template tells the user to.
    fn uncomment_startup(text: &str) -> String {
        text.lines()
            .map(|l| match l {
                "# startup = [" => "startup = [",
                "# ]" => "]",
                "#   \"python3 /p/python/tab_search.py\"," => {
                    "  \"python3 /p/python/tab_search.py\","
                }
                l => l,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn plugin_section_is_the_templates_commented_out() {
        let s = plugin_section("/p", "/b");
        assert!(s.starts_with(PLUGIN_SECTION_MARKER), "{s}");
        assert!(s.contains("Ermine 1.14.1"), "{s}");
        assert!(
            s.contains("#   \"python3 /p/python/tab_search.py\","),
            "{s}"
        );
        assert!(s.contains("#   \"/b/ermine-example-tabs\","), "{s}");
        assert!(s.contains("# \"extras.enabled\" = false"), "{s}");
        assert!(!s.contains("# --- Search engines"), "{s}");
        assert!(s.ends_with("# ]\n"), "{s}");
        assert!(s.lines().all(|l| l.starts_with('#')), "{s}");
        assert!(config_template("/p", "/b").contains(s.lines().nth(4).unwrap()));
    }

    #[test]
    fn plugin_section_goes_at_the_end_of_plain_settings() {
        let text = "\"tabs.show\" = \"never\"\n\"zoom.default\" = \"110%\"\n";
        let out = offer(text);
        assert!(
            out.starts_with(&format!("{text}\n{PLUGIN_SECTION_MARKER}")),
            "{out}"
        );
        // No newline at the end of the file: one is added, nothing else changes.
        let out = offer("\"tabs.show\" = \"never\"");
        assert!(
            out.starts_with("\"tabs.show\" = \"never\"\n\n# --- Plugins"),
            "{out}"
        );
        // Only comments: appended too.
        offer("# my notes\n");
    }

    #[test]
    fn plugin_section_goes_above_the_first_table() {
        let text = "\"tabs.show\" = \"never\"\n\n# sites\n[[pattern]]\nmatch = \"*://a.com/*\"\n\"content.javascript.jit\" = true\n";
        let out = offer(text);
        // Above the header and the comment that belongs to it, a blank line either side.
        assert!(
            out.starts_with(&format!(
                "\"tabs.show\" = \"never\"\n\n{PLUGIN_SECTION_MARKER}"
            )),
            "{out}"
        );
        assert!(out.ends_with("# ]\n\n# sites\n[[pattern]]\nmatch = \"*://a.com/*\"\n\"content.javascript.jit\" = true\n"), "{out}");
        // A startup the user uncomments there is a top-level key: it loads, and the
        // pattern still applies.
        let mut c = Config::new();
        assert_eq!(
            c.load_toml(&uncomment_startup(&out), Scope::File),
            Ok(vec![])
        );
        assert_eq!(c.startup, vec!["python3 /p/python/tab_search.py"]);
        assert_eq!(c.patterns.len(), 1);

        let text = "\"tabs.show\" = \"never\"\n[bindings.normal]\n\"<Tab>\" = \"tab-next\"\n";
        let out = offer(text);
        assert!(
            out.ends_with("# ]\n\n[bindings.normal]\n\"<Tab>\" = \"tab-next\"\n"),
            "{out}"
        );
        let mut c = Config::new();
        assert_eq!(
            c.load_toml(&uncomment_startup(&out), Scope::File),
            Ok(vec![])
        );
        assert_eq!(c.startup.len(), 1);
        // A file that is all tables gets it first.
        let out = offer("[bindings.normal]\n\"x\" = \"tab-close\"\n");
        assert!(out.starts_with(PLUGIN_SECTION_MARKER), "{out}");
    }

    /// A `[` at the start of a line inside a multi-line string or array is no table.
    #[test]
    fn plugin_section_skips_brackets_inside_values() {
        let text = "\"content.user_stylesheets\" = [\n  \"a.css\",\n]\n\"url.start_pages\" = [\n[\"x\"][0] # not toml anyway\n]\n";
        assert_eq!(
            offer_plugin_section(text, "/p", "/b"),
            PluginOffer::Unparsable
        );
        let text = "\"content.headers.user_agent\" = \"\"\"\n[not a table]\n\"\"\"\n\"url.start_pages\" = [\n  \"ermine://start\",\n  # [x]\n]\n[bindings.normal]\n\"x\" = \"tab-close\"\n";
        let out = offer(text);
        assert!(out.contains("  # [x]\n]\n\n# --- Plugins"), "{out}");
        assert!(out.contains("\"\"\"\n[not a table]\n\"\"\"\n"), "{out}");
        let text = "\"content.headers.user_agent\" = '''\n[x] ''\n'''\n[[pattern]]\nmatch = \"*://b.com/*\"\n\"zoom.default\" = \"90%\"\n";
        let out = offer(text);
        assert!(out.contains("'''\n\n# --- Plugins"), "{out}");
    }

    #[test]
    fn configured_plugins_are_left_alone() {
        for text in [
            // A startup list of their own, multi-line.
            "\"tabs.show\" = \"never\"\nstartup = [\n  \"python3 ~/x.py\",\n]\n[bindings.normal]\n\"x\" = \"tab-close\"\n",
            "startup = []\n",
            "\"extras.enabled\" = false\n",
            "# \"extras.enabled\" = false   (copied from config.example.toml)\n",
            "[extras]\nenabled = false\n",
            // Already offered, or a config written from the template.
            &config_template("/p", "/b"),
        ] {
            assert_eq!(
                offer_plugin_section(text, "/p", "/b"),
                PluginOffer::Settled,
                "{text}"
            );
        }
        assert_eq!(
            offer_plugin_section("\"tabs.show\" = \n", "/p", "/b"),
            PluginOffer::Unparsable
        );
    }

    use super::*;

    /// Found by a size sweep after the `config` fuzz target: every binding was checked
    /// against all the ones before it, so 20,000 of them took over a second, at every
    /// `:set` (`apply_config`) and in `--check-config`.
    #[test]
    fn many_bindings_flatten_in_linear_time() {
        let n = 20_000;
        let file: String = String::from("[bindings.normal]\n")
            + &(0..n)
                .map(|i| format!("\"x{i}\" = \"open {i}\"\n"))
                .collect::<String>();
        let mut c = Config::new();
        c.load_toml(&file, Scope::File).unwrap();
        c.load_toml("[bindings.normal]\n\"x1\" = \"back\"\n", Scope::Auto)
            .unwrap();
        let start = std::time::Instant::now();
        let all = c.user_bindings();
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
        assert_eq!(all.len(), n);
        // A later layer's entry replaces the earlier one and goes last, as it did.
        assert_eq!(all.iter().filter(|b| b.1 == "x1").count(), 1);
        assert_eq!(all[n - 1], ("normal".into(), "x1".into(), "back".into()));
    }

    #[test]
    fn defaults_and_get() {
        let c = Config::new();
        assert_eq!(c.get("content.javascript.enabled"), Value::Bool(true));
        assert_eq!(
            c.get("tabs.new_position.related"),
            Value::Str("next".into())
        );
        assert_eq!(c.get("no.such"), Value::Null);
        assert!(c.get("url.searchengines").get("DEFAULT").is_some());
    }

    #[test]
    fn every_default_validates() {
        for spec in SETTINGS {
            let v = default_value(spec.name).unwrap();
            if let Err(e) = validate(spec, &v) {
                panic!("{}: default {v} rejected: {e}", spec.name);
            }
        }
    }

    #[test]
    fn set_str_types() {
        let mut c = Config::new();
        assert_eq!(
            c.set_str("content.javascript.enabled", "off", None, Scope::Auto)
                .unwrap(),
            Value::Bool(false)
        );
        assert!(
            c.set_str("content.javascript.enabled", "maybe", None, Scope::Auto)
                .is_err()
        );
        assert_eq!(
            c.set_str("zoom.default", "150%", None, Scope::Auto)
                .unwrap(),
            Value::Str("150%".into())
        );
        assert!(
            c.set_str("zoom.default", "abc%", None, Scope::Auto)
                .is_err()
        );
        assert!(
            c.set_str("tabs.position", "sideways", None, Scope::Auto)
                .is_err()
        );
        assert_eq!(
            c.set_str("tabs.position", "bottom", None, Scope::Auto)
                .unwrap(),
            Value::Str("bottom".into())
        );
        assert_eq!(
            c.set_str(
                "url.start_pages",
                "[\"https://a\", \"https://b\"]",
                None,
                Scope::Auto
            )
            .unwrap(),
            Value::List(vec![
                Value::Str("https://a".into()),
                Value::Str("https://b".into())
            ])
        );
        assert_eq!(
            c.get_str_list("url.start_pages"),
            vec!["https://a", "https://b"]
        );
        assert!(
            c.set_str("zoom.levels", "[\"10%\", 5]", None, Scope::Auto)
                .is_ok()
        );
        assert!(
            c.set_str("zoom.levels", "[\"x\"]", None, Scope::Auto)
                .is_err()
        );
        assert!(
            c.set_str("input.partial_timeout", "abc", None, Scope::Auto)
                .is_err()
        );
        assert_eq!(
            c.set_str("input.partial_timeout", "0", None, Scope::Auto)
                .unwrap(),
            Value::Int(0)
        );
        assert!(c.set_str("nope.nope", "1", None, Scope::Auto).is_err());
        assert!(
            c.set_str("editor.command", "{vim = 1}", None, Scope::Auto)
                .is_err()
        );
        assert_eq!(
            c.set_str("aliases", "{q = \"quit\"}", None, Scope::Auto)
                .unwrap(),
            Value::Dict(vec![("q".into(), Value::Str("quit".into()))])
        );
    }

    #[test]
    fn temp_and_unset() {
        let mut c = Config::new();
        c.set_str("tabs.wrap", "false", None, Scope::Temp).unwrap();
        assert_eq!(c.get("tabs.wrap"), Value::Bool(false));
        assert!(!c.persistent_toml().contains("tabs.wrap"));
        c.set_str("tabs.wrap", "false", None, Scope::Auto).unwrap();
        assert!(c.persistent_toml().contains("\"tabs.wrap\" = false"));
        assert!(c.unset("tabs.wrap", None, Scope::Auto));
        assert_eq!(c.get("tabs.wrap"), Value::Bool(true));
    }

    #[test]
    fn pattern_values_per_pattern() {
        let mut c = Config::new();
        let teams = UrlPattern::parse("*://teams.microsoft.com/*").unwrap();
        let sp = UrlPattern::parse("*://*.sharepoint.com/*").unwrap();
        let name = "content.cookies.accept";
        c.set_str(name, "all", Some(&teams), Scope::File).unwrap();
        c.set_str(name, "never", Some(&teams), Scope::Temp).unwrap();
        c.set_str(name, "all", Some(&sp), Scope::Auto).unwrap();
        c.set_str("content.images", "false", Some(&sp), Scope::Auto)
            .unwrap();
        assert_eq!(
            c.pattern_values(name),
            vec![
                (teams.clone(), Value::Str("never".into())),
                (sp.clone(), Value::Str("all".into()))
            ]
        );
        assert_eq!(c.pattern_values("content.javascript.enabled"), vec![]);
    }

    #[test]
    fn patterns() {
        let mut c = Config::new();
        let pat = UrlPattern::parse("*://*.corp.example.com/*").unwrap();
        c.set_str(
            "content.javascript.enabled",
            "false",
            Some(&pat),
            Scope::Auto,
        )
        .unwrap();
        assert_eq!(c.get("content.javascript.enabled"), Value::Bool(true));
        assert_eq!(
            c.get_for(
                "content.javascript.enabled",
                Some("https://sso.corp.example.com/login")
            ),
            Value::Bool(false)
        );
        assert_eq!(
            c.get_for("content.javascript.enabled", Some("https://example.com/")),
            Value::Bool(true)
        );
        assert!(matches!(
            c.set_str("tabs.wrap", "false", Some(&pat), Scope::Auto),
            Err(ConfigError::NoPatternSupport(_))
        ));
        let toml = c.persistent_toml();
        let mut d = Config::new();
        assert!(d.load_toml(&toml, Scope::Auto).unwrap().is_empty());
        assert_eq!(
            d.get_for(
                "content.javascript.enabled",
                Some("https://a.corp.example.com/")
            ),
            Value::Bool(false)
        );
    }

    #[test]
    fn load_toml_shapes() {
        let mut c = Config::new();
        let warnings = c
            .load_toml(
                r#"
"content.javascript.enabled" = false
startup = ["python3 ~/.ermine/config.py"]
nope = 1
[tabs]
wrap = false
position = "bottom"
[tabs.new_position]
related = "last"
[url.searchengines]
DEFAULT = "https://duckduckgo.com/?q={}"
gh = "https://github.com/search?q={}"
[bindings.normal]
"gg" = "scroll top"
",q" = "quit"
[bindings.insert]
"<Ctrl-e>" = "edit-text"
[bindings.key_mappings]
"<Ctrl-6>" = "<Ctrl-^>"
[[pattern]]
match = "*://*.corp.example.com/*"
"content.javascript.enabled" = true
[pattern.content]
images = false
[[pattern]]
match = "bad pattern with spaces"
"content.images" = false
"#,
                Scope::File,
            )
            .unwrap();
        assert_eq!(c.get("content.javascript.enabled"), Value::Bool(false));
        assert_eq!(c.get("tabs.wrap"), Value::Bool(false));
        assert_eq!(c.get("tabs.position"), Value::Str("bottom".into()));
        assert_eq!(
            c.get("tabs.new_position.related"),
            Value::Str("last".into())
        );
        assert_eq!(
            c.get("url.searchengines").get("gh").unwrap().as_str(),
            Some("https://github.com/search?q={}")
        );
        let b = c.user_bindings();
        assert!(b.contains(&("normal".into(), "gg".into(), "scroll top".into())));
        assert!(b.contains(&("insert".into(), "<Ctrl-e>".into(), "edit-text".into())));
        assert_eq!(
            c.get("bindings.key_mappings")
                .get("<Ctrl-6>")
                .unwrap()
                .as_str(),
            Some("<Ctrl-^>")
        );
        assert_eq!(
            c.get_for(
                "content.javascript.enabled",
                Some("https://x.corp.example.com/")
            ),
            Value::Bool(true)
        );
        assert_eq!(
            c.get_for("content.images", Some("https://x.corp.example.com/")),
            Value::Bool(false)
        );
        assert_eq!(c.startup, vec!["python3 ~/.ermine/config.py"]);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("bad pattern")));
        assert!(warnings.iter().any(|w| w.contains("No option 'nope'")));
    }

    #[test]
    fn removed_settings_are_skipped_with_the_message() {
        // Every spelling of a removed name (dotted, nested, in `[[pattern]]`) is skipped with
        // the 1.0.0 message; everything else in the file applies.
        let mut c = Config::new();
        let warnings = c
            .load_toml(
                "\"auth.netrc\" = false\n\"tabs.layout\" = \"tile\"\n\
                 [content.cookies]\naccept = \"all\"\npersist_session = [\"*://*.okta.com/*\"]\n\
                 [tabs]\nwrap = false\n[tabs.tile]\npanes = 4\nratio = 0.6\n\
                 [[pattern]]\nmatch = \"*://*.corp.example.com/*\"\n\
                 \"auth.netrc\" = false\n\"content.images\" = false\n",
                Scope::File,
            )
            .unwrap();
        let expect = [
            "auth.netrc was removed in 1.0.0; use auth.netrc.enabled",
            "tabs.layout was removed in 1.0.0; use panes.layout",
            "content.cookies.persist_session was removed in 1.0.0; use auth.cookies.persist_session",
            "tabs.tile.panes was removed in 1.0.0: tabs are no longer tiled",
            "tabs.tile.ratio was removed in 1.0.0; use panes.ratio",
        ];
        for e in expect {
            assert!(
                warnings.iter().any(|w| w.starts_with(e)),
                "{e}: {warnings:?}"
            );
        }
        // The pattern's `auth.netrc` is reported too, and nothing else.
        let netrc = warnings
            .iter()
            .filter(|w| w.starts_with("auth.netrc "))
            .count();
        assert_eq!(netrc, 2, "{warnings:?}");
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        assert_eq!(c.get("content.cookies.accept"), Value::Str("all".into()));
        assert_eq!(c.get("tabs.wrap"), Value::Bool(false));
        assert_eq!(
            c.get_for("content.images", Some("https://x.corp.example.com/")),
            Value::Bool(false)
        );
        // The old values went nowhere: the new settings keep their defaults.
        assert_eq!(c.get("auth.netrc.enabled"), Value::Bool(true));
        assert_eq!(c.get("panes.ratio"), Value::Float(0.55));
        assert!(c.get_str_list("auth.cookies.persist_session").is_empty());
        assert_eq!(c.get("auth.netrc"), Value::Null);

        // `:set` and RPC `config.set` refuse a removed name with the same message.
        let err = c
            .set_str("auth.netrc", "true", None, Scope::Auto)
            .unwrap_err();
        assert_eq!(
            err,
            ConfigError::Removed("auth.netrc was removed in 1.0.0; use auth.netrc.enabled".into())
        );
        let err = c
            .set("tabs.layout", Value::Str("tile".into()), None, Scope::Temp)
            .unwrap_err();
        assert!(err.to_string().contains("use panes.layout"), "{err}");
        assert!(!c.unset("auth.netrc", None, Scope::Auto));
        assert!(!c.persistent_toml().contains("auth.netrc"));
        assert_eq!(no_such_setting("nope").to_string(), "No option 'nope'");
        assert!(matches!(
            no_such_setting("tabs.tile.panes"),
            ConfigError::Removed(_)
        ));
    }

    #[test]
    fn pane_settings() {
        let mut c = Config::new();
        assert_eq!(c.get("panes.layout"), Value::Str("tile".into()));
        assert_eq!(c.get("panes.new_position"), Value::Str("stack".into()));
        assert_eq!(c.get("panes.masters"), Value::Int(1));
        c.set_str("panes.layout", "monocle", None, Scope::Temp)
            .unwrap();
        assert!(
            c.set_str("panes.layout", "single", None, Scope::Temp)
                .is_err()
        );
    }

    #[test]
    fn pane_borders_setting() {
        let s = spec("panes.borders").unwrap();
        assert_eq!(s.ty, "Bool");
        assert!(!s.supports_pattern && !s.restart);
        let mut c = Config::new();
        assert_eq!(c.get("panes.borders"), Value::Bool(true));
        // `xb` is a bare `config-cycle panes.borders`; the shell cycles a bool through
        // `true false`, as qutebrowser toggles it.
        assert_eq!(
            c.cycle("panes.borders", &["true", "false"], None, Scope::Temp)
                .unwrap(),
            Value::Bool(false)
        );
        assert!(!c.get_bool("panes.borders"));
        assert_eq!(
            c.cycle("panes.borders", &["true", "false"], None, Scope::Temp)
                .unwrap(),
            Value::Bool(true)
        );
        let pattern = UrlPattern::parse("*://example.com/*").unwrap();
        assert!(
            c.set_str("panes.borders", "false", Some(&pattern), Scope::Temp)
                .is_err()
        );
    }

    #[test]
    fn layers() {
        let mut c = Config::new();
        c.load_toml(
            "\"tabs.wrap\" = false\n[bindings.normal]\n\",t\" = \"tab-next\"",
            Scope::File,
        )
        .unwrap();
        c.set_str("tabs.position", "bottom", None, Scope::Auto)
            .unwrap();
        c.set_str("tabs.wrap", "true", None, Scope::Temp).unwrap();
        assert_eq!(c.get("tabs.wrap"), Value::Bool(true));
        let toml = c.persistent_toml();
        assert!(toml.contains("tabs.position"), "{toml}");
        assert!(
            !toml.contains("tabs.wrap"),
            "config.toml and temp values must not persist: {toml}"
        );
        assert!(!toml.contains("bindings"), "{toml}");
        // unset drops :set and :set -t, never the config.toml value
        assert!(c.unset("tabs.wrap", None, Scope::Auto));
        assert_eq!(c.get("tabs.wrap"), Value::Bool(false));
        c.bind("normal", ",t", Some("tab-prev"), Scope::Auto);
        let b = c.user_bindings();
        assert!(b.contains(&("normal".into(), ",t".into(), "tab-prev".into())));
        assert!(!b.contains(&("normal".into(), ",t".into(), "tab-next".into())));
        assert!(c.restore_binding("normal", ",t"));
        assert!(
            !c.persistent_toml().contains("bindings"),
            "{}",
            c.persistent_toml()
        );
        assert!(
            c.user_bindings()
                .contains(&("normal".into(), ",t".into(), "tab-next".into()))
        );
        // An unbind survives the autoconfig round trip as an unbind, not as a command "null".
        c.bind("normal", "d", None, Scope::Auto);
        let mut d = Config::new();
        d.load_toml(&c.persistent_toml(), Scope::Auto).unwrap();
        assert!(
            d.user_bindings()
                .contains(&("normal".into(), "d".into(), "".into()))
        );
        // Pattern-scoped lookup by the pattern itself.
        let pat = UrlPattern::parse("*://example.org/*").unwrap();
        d.set_str(
            "content.javascript.enabled",
            "false",
            Some(&pat),
            Scope::Auto,
        )
        .unwrap();
        assert_eq!(
            d.get_pattern("content.javascript.enabled", &pat),
            Value::Bool(false)
        );
        assert_eq!(d.get("content.javascript.enabled"), Value::Bool(true));
    }

    #[test]
    fn bind_and_cycle() {
        let mut c = Config::new();
        c.bind("normal", ",x", Some("open example.com"), Scope::Auto);
        c.bind("normal", "d", None, Scope::Auto);
        let b = c.user_bindings();
        assert!(b.contains(&("normal".into(), ",x".into(), "open example.com".into())));
        assert!(b.contains(&("normal".into(), "d".into(), "".into())));
        assert_eq!(
            c.cycle("tabs.position", &["bottom", "top"], None, Scope::Auto)
                .unwrap(),
            Value::Str("bottom".into())
        );
        assert_eq!(
            c.cycle("tabs.position", &["bottom", "top"], None, Scope::Auto)
                .unwrap(),
            Value::Str("top".into())
        );
        assert_eq!(
            c.cycle("tabs.position", &["bottom", "top"], None, Scope::Auto)
                .unwrap(),
            Value::Str("bottom".into())
        );
    }

    #[test]
    fn unsupported_values_are_refused() {
        let mut c = Config::new();
        c.set_str("tabs.position", "bottom", None, Scope::Auto)
            .unwrap();
        let err = c
            .set_str("tabs.position", "left", None, Scope::Auto)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Invalid value for tabs.position: vertical tab bars (left, right) are not supported; use top or bottom"
        );
        assert_eq!(c.get_string("tabs.position"), "bottom");
        assert!(
            c.set_str("tabs.show", "switching", None, Scope::Temp)
                .is_ok()
        );
    }
}
