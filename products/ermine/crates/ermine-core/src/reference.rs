//! The complete list of settings at the end of `config.example.toml`: every setting in
//! [`SETTINGS`], generated from the table so a new one cannot be left out, each as a
//! commented-out line at its default with a one-line description, grouped by the first
//! segment of its name. The settings Ermine accepts but ignores (`support::UNSUPPORTED`)
//! come last, under a heading that says so.
//!
//! Every setting line starts with `# ` and every note with `##`: deleting the `# ` in
//! front of every line that has one gives valid TOML (spec 1.1, which the `toml` crate
//! reads: a long list or table spans lines) that sets every setting to its default.

use crate::config::Value;
use crate::settings::{SETTINGS, SettingSpec, default_value};
use std::fmt::Write as _;

/// Lines longer than this put a list or table one element per line.
const WIDTH: usize = 92;

/// Descriptions are cut to a line of about this many characters.
const DESC_WIDTH: usize = 100;

/// The section a setting is listed under: the first segment of its name, `general` for
/// a name without a dot (as `docs/reference/SETTINGS.md` groups them).
pub fn section_of(name: &str) -> &str {
    name.split_once('.').map_or("general", |(s, _)| s)
}

/// The list: a note on how to read it, then one block per section in [`SETTINGS`] order,
/// then the ignored settings grouped by why.
pub fn settings_reference() -> String {
    let mut out = String::with_capacity(64 * 1024);
    out.push_str(
        "## ===============================================================================\n\
         ## Every setting, at its default\n\
         ## ===============================================================================\n\
         ## Generated from the settings table of this Ermine, so nothing is missing. To use\n\
         ## one, copy its line into config.toml and delete the \"# \" in front (for a value\n\
         ## over several lines, every one of them). These are top-level keys: in config.toml\n\
         ## they go above the first [table] line. A list or table replaces the default as a\n\
         ## whole. \"null\" means unset. The description is cut to one line: :help NAME or\n\
         ## ermine://settings has all of it, with the allowed values.\n",
    );
    let supported = || {
        SETTINGS
            .iter()
            .filter(|s| crate::support::reason(s.name).is_none())
    };
    let mut sections: Vec<&str> = Vec::new();
    for s in supported() {
        let sec = section_of(s.name);
        if !sections.contains(&sec) {
            sections.push(sec);
        }
    }
    for sec in sections {
        let _ = write!(out, "\n## --- {sec} ");
        dashes(&mut out, sec.len() + 8);
        for s in supported().filter(|s| section_of(s.name) == sec) {
            setting(&mut out, s);
        }
    }
    out.push_str(
        "\n## ===============================================================================\n\
         ## Accepted but ignored\n\
         ## ===============================================================================\n\
         ## Ermine reads these so a qutebrowser configuration loads unchanged, but they have\n\
         ## no effect; :set and ermine --check-config say so.\n",
    );
    for (why, names) in crate::support::UNSUPPORTED {
        out.push('\n');
        note(&mut out, why);
        for name in *names {
            if let Some(s) = crate::config::spec(name) {
                setting(&mut out, s);
            }
        }
    }
    out
}

/// `text` as `## ` lines, wrapped at words to the width of the headings.
fn note(out: &mut String, text: &str) {
    let mut line = String::from("##");
    for word in text.split_whitespace() {
        if line.len() > 2 && line.len() + 1 + word.len() > 84 {
            out.push_str(&line);
            out.push('\n');
            line = String::from("##");
        }
        line.push(' ');
        line.push_str(word);
    }
    out.push_str(&line);
    out.push('\n');
}

/// A heading's trailing dashes, out to the width of the curated template's headings.
fn dashes(out: &mut String, used: usize) {
    out.push_str(&"-".repeat(84usize.saturating_sub(used).max(3)));
    out.push('\n');
}

/// One setting: `# "name" = default   # description`, the value over several lines when
/// it does not fit on one.
fn setting(out: &mut String, s: &SettingSpec) {
    let value = default_value(s.name).unwrap_or(Value::Null);
    let desc = one_line(s.desc);
    let head = format!("\"{}\" = ", escape(s.name));
    let flat = format!("{head}{}", inline(&value));
    if flat.len() + 2 <= WIDTH || !expandable(&value) {
        let _ = writeln!(out, "# {flat}   # {desc}");
        return;
    }
    let _ = write!(out, "# {head}");
    block(out, &value, 0, Some(&desc));
}

/// Whether a value can be written over several lines: a list or table with something in
/// it.
fn expandable(v: &Value) -> bool {
    match v {
        Value::List(l) => !l.is_empty(),
        Value::Dict(d) => !d.is_empty(),
        _ => false,
    }
}

/// A list or table one element per line (`indent` levels deep), each element that does
/// not fit on its line opened up the same way. `desc` goes after the opening bracket.
fn block(out: &mut String, v: &Value, indent: usize, desc: Option<&str>) {
    let (open, close) = match v {
        Value::List(_) => ('[', ']'),
        _ => ('{', '}'),
    };
    out.push(open);
    if let Some(d) = desc {
        let _ = write!(out, "   # {d}");
    }
    out.push('\n');
    let pad = "  ".repeat(indent + 1);
    let mut item = |prefix: String, v: &Value| {
        let flat = format!("{pad}{prefix}{}", inline(v));
        if flat.len() + 3 <= WIDTH || !expandable(v) {
            let _ = writeln!(out, "# {flat},");
        } else {
            let _ = write!(out, "# {pad}{prefix}");
            block(out, v, indent + 1, None);
        }
    };
    match v {
        Value::List(l) => l.iter().for_each(|e| item(String::new(), e)),
        Value::Dict(d) => d
            .iter()
            .for_each(|(k, e)| item(format!("{} = ", key(k)), e)),
        _ => {}
    }
    let pad = "  ".repeat(indent);
    let comma = if indent > 0 { "," } else { "" };
    let _ = writeln!(out, "# {pad}{close}{comma}");
}

/// A value as TOML on one line. TOML has no null: qutebrowser's None is the string
/// "null", which `Config::set` reads back as unset (`config::to_toml` writes it so too).
pub fn inline(v: &Value) -> String {
    match v {
        Value::Null => "\"null\"".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) if f.is_nan() => "nan".into(),
        Value::Float(f) if f.is_infinite() => if *f > 0.0 { "inf" } else { "-inf" }.into(),
        // Debug keeps the point (`1.0`), which tells TOML it is a float.
        Value::Float(f) => format!("{f:?}"),
        Value::Str(s) => format!("\"{}\"", escape(s)),
        Value::List(l) => {
            let items: Vec<String> = l.iter().map(inline).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Dict(d) if d.is_empty() => "{}".into(),
        Value::Dict(d) => {
            let items: Vec<String> = d
                .iter()
                .map(|(k, v)| format!("{} = {}", key(k), inline(v)))
                .collect();
            format!("{{ {} }}", items.join(", "))
        }
    }
}

/// A table key: bare when TOML allows it, else a quoted string.
fn key(k: &str) -> String {
    if !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        k.to_string()
    } else {
        format!("\"{}\"", escape(k))
    }
}

/// The inside of a TOML basic string.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// A description on one line: whitespace folded, the first sentence, and that cut at a
/// word with "..." when it is still longer than [`DESC_WIDTH`].
fn one_line(desc: &str) -> String {
    let folded = desc.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = first_sentence(&folded);
    if first.chars().count() <= DESC_WIDTH {
        return first.to_string();
    }
    let mut cut = String::new();
    for word in first.split(' ') {
        if cut.chars().count() + word.chars().count() + 1 > DESC_WIDTH - 3 {
            break;
        }
        if !cut.is_empty() {
            cut.push(' ');
        }
        cut.push_str(word);
    }
    // "... e.g...." reads as a typo: a cut never ends on an abbreviation or a stop.
    let mut cut = cut.as_str();
    for abbr in [" e.g.", " i.e.", " etc."] {
        cut = cut.strip_suffix(abbr).unwrap_or(cut);
    }
    let cut = cut.trim_end_matches([',', ';', ':', '.', ' ', '(']);
    format!("{cut}...")
}

/// `text` up to and with the first full stop that ends a sentence: followed by a space,
/// outside a `code span` and not the stop of "e.g." or "i.e.".
fn first_sentence(text: &str) -> &str {
    let mut code = false;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        match c {
            '`' => code = !code,
            '.' if !code && bytes.get(i + 1) == Some(&b' ') => {
                let before = &text[..i];
                if !(before.ends_with("e.g") || before.ends_with("i.e") || before.ends_with("etc"))
                {
                    return &text[..=i];
                }
            }
            _ => {}
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Scope};

    /// Every line with the "# " in front taken off, the notes (`##`) left as they are:
    /// what a user gets who uncomments the whole list.
    fn uncommented(text: &str) -> String {
        text.lines()
            .map(|l| l.strip_prefix("# ").unwrap_or(l))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Tables compared without their order (TOML tables come back sorted).
    fn normalized(v: &Value) -> Value {
        match v {
            Value::List(l) => Value::List(l.iter().map(normalized).collect()),
            Value::Dict(d) => {
                let mut d: Vec<(String, Value)> =
                    d.iter().map(|(k, v)| (k.clone(), normalized(v))).collect();
                d.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Dict(d)
            }
            other => other.clone(),
        }
    }

    #[test]
    fn every_setting_appears_exactly_once() {
        let text = settings_reference();
        for s in SETTINGS {
            let start = format!("# \"{}\" = ", escape(s.name));
            let n = text.lines().filter(|l| l.starts_with(&start)).count();
            assert_eq!(n, 1, "{} is listed {n} times", s.name);
        }
        let listed = text.lines().filter(|l| l.starts_with("# \"")).count();
        assert_eq!(listed, SETTINGS.len(), "a line starts a setting twice");
        for name in crate::support::names() {
            let at = text.find(&format!("# \"{name}\" = ")).unwrap();
            assert!(
                at > text.find("## Accepted but ignored").unwrap(),
                "{name} is ignored but listed above the ignored ones"
            );
        }
    }

    #[test]
    fn uncommented_it_parses_and_sets_every_default() {
        let text = uncommented(&settings_reference());
        let mut c = Config::new();
        assert_eq!(c.load_toml(&text, Scope::File), Ok(vec![]));
        for s in SETTINGS {
            let got = c.user_value(s.name);
            assert!(got.is_some(), "{} was not set", s.name);
            let want = default_value(s.name).unwrap_or(Value::Null);
            assert_eq!(
                normalized(got.unwrap()),
                normalized(&want),
                "{} does not come back as its default",
                s.name
            );
        }
    }

    #[test]
    fn it_is_the_same_bytes_every_time() {
        assert_eq!(settings_reference(), settings_reference());
    }

    #[test]
    fn every_setting_has_a_default() {
        for s in SETTINGS {
            assert!(default_value(s.name).is_some(), "{}", s.name);
        }
    }

    #[test]
    fn lines_are_comments_or_notes() {
        for l in settings_reference().lines() {
            assert!(
                l.is_empty() || l.starts_with("# ") || l.starts_with("##"),
                "{l:?}"
            );
        }
    }

    #[test]
    fn descriptions_fit_on_a_line() {
        assert_eq!(one_line("One. Two."), "One.");
        assert_eq!(
            one_line("Use e.g. `a. b` here.\nMore."),
            "Use e.g. `a. b` here."
        );
        let long = "word ".repeat(40);
        let cut = one_line(&long);
        assert!(
            cut.ends_with("...") && cut.chars().count() <= DESC_WIDTH,
            "{cut}"
        );
    }

    #[test]
    fn values_are_toml() {
        assert_eq!(inline(&Value::Float(1.0)), "1.0");
        assert_eq!(inline(&Value::Null), "\"null\"");
        assert_eq!(inline(&Value::Str("a\"b\\c\nd".into())), r#""a\"b\\c\nd""#);
        assert_eq!(
            inline(&Value::Dict(vec![
                ("<Ctrl-x>".into(), Value::Int(1)),
                ("ok".into(), Value::List(vec![]))
            ])),
            r#"{ "<Ctrl-x>" = 1, ok = [] }"#
        );
    }
}
