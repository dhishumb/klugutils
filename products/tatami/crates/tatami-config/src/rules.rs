//! `tatami rule add|list|remove`, and the overview's key that writes the
//! same rule: placing an app on a workspace without knowing its id or
//! editing TOML by hand.
//!
//! The file is edited as text, in place, so every comment and blank line
//! the user wrote stays: an `app_workspaces` entry is put into (or taken
//! out of) the array where it stands, a `[[rules]]` block is appended (or
//! cut out whole). Where things are comes from the real parser's spans,
//! never from guessing at TOML by line. Every edit is checked twice by
//! the real parser: the file must parse before it is touched (a config
//! that does not is never rewritten), and the result must parse, warn no
//! more than before and say what was asked, or nothing is written. The
//! write is a temporary file beside the config renamed over it, so a
//! crash or a full disk leaves the old file whole; a config that is a
//! link is written through to the file it points at.

use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml::Spanned;

use crate::{Config, app_matches, app_workspace_name};

/// What `rule add` asks for. `workspace: None` is the app's own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSpec {
    pub app: String,
    pub workspace: Option<String>,
    pub follow: bool,
}

impl RuleSpec {
    /// The workspace the app's windows go to.
    pub fn workspace_name(&self) -> String {
        match &self.workspace {
            Some(w) => w.clone(),
            None => app_workspace_name(&self.app),
        }
    }

    /// An entry of `app_workspaces` does it (the app's own name, no
    /// follow); otherwise it takes a `[[rules]]` block.
    fn is_list_entry(&self) -> bool {
        !self.follow && self.workspace_name() == app_workspace_name(&self.app)
    }

    /// The refusals: a name that cannot match an app or be written, a
    /// workspace no workspace can be called.
    pub fn check(&self) -> Result<(), String> {
        check_app(&self.app)?;
        tatami_protocol::check_workspace_name(&self.workspace_name())
            .map_err(|e| format!("workspace {e}"))
    }
}

/// The longest app name a rule takes, in characters.
const APP_MAX: usize = 64;

fn check_app(app: &str) -> Result<(), String> {
    let a = app.trim();
    if a.is_empty() {
        return Err("a rule needs an app: its name as the Dock shows it (zoom, chrome)".into());
    }
    if a.chars().count() > APP_MAX {
        return Err(format!("an app name is at most {APP_MAX} characters"));
    }
    if a.chars().any(char::is_control) {
        return Err("an app name is one line of text".into());
    }
    if !a.chars().any(char::is_alphanumeric) {
        return Err(format!(
            "`{a}` has no letter or digit, so it matches no app"
        ));
    }
    Ok(())
}

/// The parts of the file an edit needs, with where they are.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Shape {
    workspaces: Option<Spanned<WsShape>>,
    rules: Vec<Spanned<toml::Table>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WsShape {
    app_workspaces: Option<Spanned<Vec<Spanned<String>>>>,
}

fn shape(text: &str) -> Result<Shape, String> {
    toml::from_str(text).map_err(|e| e.to_string())
}

/// `s` as a TOML basic string.
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether `entry` (a list entry, or a rule's `app` / `app_id`) is the
/// app `app` names: the same text in any case, or the same workspace
/// name made of it.
fn same_app(entry: &str, app: &str) -> bool {
    entry.trim().eq_ignore_ascii_case(app.trim())
        || app_workspace_name(entry) == app_workspace_name(app)
}

/// The start of the line `at` is on.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Just past the end of the line `at` is on (its newline included).
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// Cut `ranges` out of `text` (they do not overlap).
fn cut(text: &str, mut ranges: Vec<Range<usize>>) -> String {
    ranges.sort_by_key(|r| r.start);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in ranges {
        out.push_str(&text[at..r.start]);
        at = r.end;
    }
    out.push_str(&text[at..]);
    out
}

/// `text` without anything that names `app`: its `app_workspaces` entry
/// and every `[[rules]]` block whose `app` or `app_id` is it. Returns the
/// new text and how many were taken out.
pub fn remove_text(text: &str, app: &str) -> Result<(String, usize), String> {
    let sh = shape(text)?;
    let mut ranges: Vec<Range<usize>> = Vec::new();
    if let Some(list) = sh
        .workspaces
        .as_ref()
        .and_then(|w| w.get_ref().app_workspaces.as_ref())
    {
        let items = list.get_ref();
        for (i, item) in items.iter().enumerate() {
            if !same_app(item.get_ref(), app) {
                continue;
            }
            let s = item.span();
            // The entry and the comma after it, up to the next entry (so a
            // comment of its own goes with it). The last one takes its own
            // comma, or with none the comma before it.
            let r = match items.get(i + 1) {
                Some(next) => s.start..next.span().start,
                None => {
                    let rest = &text[s.end..list.span().end];
                    let comma = rest
                        .find(|c: char| !c.is_whitespace())
                        .filter(|&j| rest[j..].starts_with(','))
                        .map(|j| j + 1);
                    match (comma, i.checked_sub(1).map(|p| &items[p])) {
                        (Some(c), _) => s.start..s.end + c,
                        (None, Some(prev))
                            if !ranges.iter().any(|r| r.contains(&prev.span().start)) =>
                        {
                            prev.span().end..s.end
                        }
                        (None, _) => s.start..s.end,
                    }
                }
            };
            ranges.push(r);
        }
    }
    for (i, rule) in sh.rules.iter().enumerate() {
        let names = ["app", "app_id"]
            .iter()
            .filter_map(|k| rule.get_ref().get(*k).and_then(|v| v.as_str()))
            .any(|n| same_app(n, app));
        if !names {
            continue;
        }
        // The block: its header line to the end of its last line, which
        // is where the next table starts or the file ends. Comments and
        // blank lines just above the next table are left to it.
        let head = rule.span();
        if !text[head.clone()].starts_with("[[") {
            return Err("a [[rules]] entry is not a [[rules]] block; edit that one by hand".into());
        }
        let start = line_start(text, head.start);
        let next = sh
            .rules
            .get(i + 1)
            .map(|r| line_start(text, r.span().start))
            .into_iter()
            .chain(next_header(text, head.end))
            .min()
            .unwrap_or(text.len());
        let body = &text[start..next];
        let keep_tail = trailing_comments(body);
        // A block that ends the file takes the blank line `add` put
        // before it, so an add and a remove leave the file as it was.
        let start = if next == text.len() && text[..start].ends_with("\n\n") {
            start - 1
        } else {
            start
        };
        ranges.push(start..next - keep_tail);
    }
    let n = ranges.len();
    Ok((cut(text, ranges), n))
}

/// Where the next table header after `from` starts: a line whose first
/// non-blank character is `[`, outside any array value. The spans of the
/// parsed file say where values are; this only has to skip the lines of
/// a multi-line array, which `rule add` never writes inside a rule.
fn next_header(text: &str, from: usize) -> Option<usize> {
    let mut at = line_end(text, from);
    let mut depth = 0i32;
    while at < text.len() {
        let end = line_end(text, at);
        let line = &text[at..end];
        let code = strip_comment(line);
        if depth == 0 && code.trim_start().starts_with('[') {
            return Some(at);
        }
        for c in code.chars() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
        depth = depth.max(0);
        at = end;
    }
    None
}

/// A line's text before a `#` that is not inside a string.
fn strip_comment(line: &str) -> &str {
    let mut in_str: Option<char> = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match in_str {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => in_str = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => in_str = Some(c),
            None if c == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

/// How many bytes at the end of a rule block are comment or blank lines
/// that belong to what follows it.
fn trailing_comments(body: &str) -> usize {
    let mut keep = 0;
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    for l in lines.iter().skip(1).rev() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            keep += l.len();
        } else {
            break;
        }
    }
    // One blank line stays between what came before and what follows.
    let tail = &body[body.len() - keep..];
    match tail.find(|c: char| !c.is_whitespace()) {
        Some(_) => keep,
        None => 0,
    }
}

/// `text` with `spec` in it: whatever named the app before is taken out
/// first (the new rule replaces it), then an `app_workspaces` entry or a
/// `[[rules]]` block at the end goes in.
pub fn add_text(text: &str, spec: &RuleSpec) -> Result<String, String> {
    spec.check()?;
    let (text, _) = remove_text(text, &spec.app)?;
    let app = spec.app.trim();
    if !spec.is_list_entry() {
        let mut out = text;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str("[[rules]]\n");
        out.push_str(&format!("app = {}\n", quoted(app)));
        out.push_str(&format!("workspace = {}\n", quoted(&spec.workspace_name())));
        if spec.follow {
            out.push_str("follow = true\n");
        }
        return Ok(out);
    }
    let sh = shape(&text)?;
    let entry = quoted(app);
    let Some(ws) = sh.workspaces.as_ref() else {
        let mut out = text;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("[workspaces]\napp_workspaces = [{entry}]\n"));
        return Ok(out);
    };
    let mut out = text.clone();
    match ws.get_ref().app_workspaces.as_ref() {
        Some(list) => match list.get_ref().last() {
            // After the last entry, so a trailing comma and the comments
            // stay where they were.
            Some(last) => out.insert_str(last.span().end, &format!(", {entry}")),
            None => out.replace_range(list.span(), &format!("[{entry}]")),
        },
        None => {
            let head = ws.span();
            if !text[head.clone()].starts_with('[') {
                return Err(
                    "[workspaces] is not a table of its own here; add app_workspaces by hand"
                        .into(),
                );
            }
            out.insert_str(
                line_end(&text, head.start),
                &format!("app_workspaces = [{entry}]\n"),
            );
        }
    }
    Ok(out)
}

/// The config's file to write: the file itself when the config is a link
/// to it (a dotfiles checkout), so the link stays a link.
fn target_of(path: &Path) -> PathBuf {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    }
}

/// The config's text; a missing file is the starter template, so the
/// first rule lands in a file that says what everything else is.
fn read(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(crate::CONFIG_TEMPLATE.to_string())
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Replace `path` with `text` all at once: a temporary file beside it,
/// flushed, given the old file's permissions, renamed over it.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".into());
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        if let Ok(m) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// Parse `text` as the daemon would; the error names the file.
fn parse(text: &str, path: &Path) -> Result<Config, String> {
    Config::parse(text, path).map_err(|e| e.to_string())
}

/// Edit the config at `path` with `f`, which gets the current text and
/// returns the new one and what to say. Refused, with nothing written,
/// when the file does not parse now, or when the result does not parse,
/// warns more than the file did, or fails `check`.
fn edit(
    path: &Path,
    f: impl FnOnce(&str) -> Result<(String, String), String>,
    check: impl FnOnce(&Config) -> bool,
) -> Result<String, String> {
    let file = target_of(path);
    let old = read(&file)?;
    let before = parse(&old, path).map_err(|e| {
        format!("the config does not parse, so it is left as it is; fix it first: {e}")
    })?;
    let (new, said) = f(&old)?;
    if new == old {
        return Ok(said);
    }
    let after =
        parse(&new, path).map_err(|e| format!("not written: the edit would break it: {e}"))?;
    if after.warnings.len() > before.warnings.len() {
        return Err(format!(
            "not written: the edit would add a warning: {}",
            after.warnings.last().map(String::as_str).unwrap_or("")
        ));
    }
    if !check(&after) {
        return Err(
            "not written: the edited config does not say what was asked; edit it by hand".into(),
        );
    }
    write_atomic(&file, &new)?;
    Ok(said)
}

/// Whether `cfg` sends `app` to `spec`'s workspace, as asked.
fn says(cfg: &Config, spec: &RuleSpec) -> bool {
    let ws = spec.workspace_name();
    let app = spec.app.trim();
    let in_list = cfg
        .workspaces
        .app_workspaces
        .iter()
        .any(|a| same_app(a, app) && app_workspace_name(a) == ws);
    let in_rules = cfg.rules.iter().any(|r| {
        r.app.as_deref().is_some_and(|a| same_app(a, app))
            && r.workspace.as_deref() == Some(ws.as_str())
            && r.follow == spec.follow
    });
    if spec.is_list_entry() {
        in_list
            && !cfg
                .rules
                .iter()
                .any(|r| r.app.as_deref().is_some_and(|a| same_app(a, app)))
    } else {
        in_rules
            && !cfg
                .workspaces
                .app_workspaces
                .iter()
                .any(|a| same_app(a, app))
    }
}

/// `rule add`: the app's new windows go to the workspace (the first one
/// makes it). Returns what to say.
pub fn add(path: &Path, spec: &RuleSpec) -> Result<String, String> {
    spec.check()?;
    let ws = spec.workspace_name();
    let app = spec.app.trim().to_string();
    let follow = if spec.follow {
        " and you are taken there"
    } else {
        " (you stay where you are)"
    };
    let said = format!(
        "new {app} windows open on workspace {ws}{follow}; the first one makes it. \
         Windows already open stay where they are."
    );
    edit(
        path,
        |t| add_text(t, spec).map(|n| (n, said)),
        |c| says(c, spec),
    )
}

/// `rule remove`: nothing sends the app anywhere any more. Returns what
/// to say; an app no rule names is an error.
pub fn remove(path: &Path, app: &str) -> Result<String, String> {
    check_app(app)?;
    let app = app.trim().to_string();
    edit(
        path,
        |t| {
            let (new, n) = remove_text(t, &app)?;
            if n == 0 {
                return Err(format!(
                    "no rule names {app}; `tatami rule list` shows them"
                ));
            }
            Ok((
                new,
                format!("removed the rule for {app}; its workspace stays until you delete it"),
            ))
        },
        |c| {
            !c.workspaces
                .app_workspaces
                .iter()
                .any(|a| same_app(a, &app))
                && !c.rules.iter().any(|r| {
                    [&r.app, &r.app_id]
                        .into_iter()
                        .flatten()
                        .any(|n| same_app(n, &app))
                })
        },
    )
}

/// `rule list`: every rule that places or floats an app, in the order
/// they are checked. `running` is the apps the daemon has (`(bundle id,
/// name)`), when it answered: each name says which it matches, and a
/// name that matches two is said.
pub fn list_text(cfg: &Config, running: Option<&[(Option<String>, String)]>) -> String {
    let mut out = String::new();
    let apps: Vec<(Option<&str>, &str)> = running
        .unwrap_or(&[])
        .iter()
        .map(|(b, n)| (b.as_deref(), n.as_str()))
        .collect();
    let seen = |name: &str| -> String {
        if running.is_none() {
            return String::new();
        }
        let mut hit: Vec<&str> = apps
            .iter()
            .filter(|(b, n)| app_matches(name, *b, n))
            .map(|(_, n)| *n)
            .collect();
        hit.sort_unstable();
        hit.dedup();
        match hit.as_slice() {
            [] => "  (not running)".to_string(),
            [one] => format!("  (running: {one})"),
            many => format!(
                "  (matches {} running apps: {}; both go there; a longer name picks one)",
                many.len(),
                many.join(", ")
            ),
        }
    };
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for r in &cfg.rules {
        let who = r
            .app
            .clone()
            .or_else(|| r.app_id.clone())
            .or_else(|| r.app_name_regex.as_ref().map(|p| format!("name ~ {p}")))
            .or_else(|| r.title_regex.as_ref().map(|p| format!("title ~ {p}")))
            .unwrap_or_default();
        let what = if r.ignore {
            "left alone".to_string()
        } else {
            let mut w = Vec::new();
            if let Some(ws) = &r.workspace {
                w.push(format!("workspace {ws}"));
            }
            if r.float {
                w.push("floats".to_string());
            }
            if r.follow {
                w.push("follow".to_string());
            }
            w.join(", ")
        };
        let note = r.app.as_deref().map(seen).unwrap_or_default();
        rows.push((who, what, note));
    }
    for a in &cfg.workspaces.app_workspaces {
        rows.push((
            a.clone(),
            format!("workspace {}", app_workspace_name(a)),
            seen(a),
        ));
    }
    if rows.is_empty() {
        out.push_str(
            "no rules: `tatami rule add zoom` puts new zoom windows on a workspace called zoom\n",
        );
        return out;
    }
    let w = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0);
    for (who, what, note) in rows {
        out.push_str(&format!("{who:<w$}  → {what}{note}\n"));
    }
    if running.is_none() {
        out.push_str("(tatamid did not answer: which apps each name matches is not shown)\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(app: &str, ws: Option<&str>, follow: bool) -> RuleSpec {
        RuleSpec {
            app: app.into(),
            workspace: ws.map(str::to_string),
            follow,
        }
    }

    fn cfg(text: &str) -> Config {
        Config::parse(text, Path::new("t.toml")).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tatami-rules-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const COMMENTED: &str = "\
# my config
[general]
leader = \"alt\"   # keep alt

# workspaces, by hand
[workspaces]
model = \"per-monitor\"  # the default
names = []

# a rule of mine
[[rules]]
app_id = \"com.apple.calculator\"   # floats anyway
float = true

[keys]
preset = \"tatami\"
";

    #[test]
    fn add_list_and_remove_round_trip_a_commented_config() {
        let dir = scratch("round");
        let path = dir.join("config.toml");
        std::fs::write(&path, COMMENTED).unwrap();
        for app in ["zoom", "chrome", "ermine"] {
            add(&path, &spec(app, None, false)).unwrap();
        }
        add(&path, &spec("Bruno", Some("api"), true)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        // Every comment the user wrote is still there, in place.
        for l in COMMENTED.lines().filter(|l| l.contains('#')) {
            assert!(text.contains(l), "lost `{l}`:\n{text}");
        }
        assert!(
            text.contains("app_workspaces = [\"zoom\", \"chrome\", \"ermine\"]\n"),
            "{text}"
        );
        let c = cfg(&text);
        assert_eq!(c.workspaces.app_workspaces, ["zoom", "chrome", "ermine"]);
        assert_eq!(c.rules.len(), 2);
        assert_eq!(c.rules[1].app.as_deref(), Some("Bruno"));
        assert_eq!(c.rules[1].workspace.as_deref(), Some("api"));
        assert!(c.rules[1].follow);
        // Listed, with what is running.
        let running = vec![
            (Some("us.zoom.xos".to_string()), "zoom.us".to_string()),
            (
                Some("com.google.Chrome".to_string()),
                "Google Chrome".to_string(),
            ),
        ];
        let l = list_text(&c, Some(&running));
        // The names line up in a column; compare with the gaps squeezed.
        let squeezed: Vec<String> = l
            .lines()
            .map(|x| x.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            squeezed,
            [
                "com.apple.calculator → floats",
                "Bruno → workspace api, follow (not running)",
                "zoom → workspace zoom (running: zoom.us)",
                "chrome → workspace chrome (running: Google Chrome)",
                "ermine → workspace ermine (not running)",
            ],
            "{l}"
        );
        // Removed, the file is the one we started from but for the list.
        for app in ["chrome", "zoom", "ermine", "bruno"] {
            remove(&path, app).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            COMMENTED.replace("[workspaces]\n", "[workspaces]\napp_workspaces = []\n"),
            "{text}"
        );
        assert!(
            remove(&path, "zoom")
                .unwrap_err()
                .contains("no rule names zoom")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_bad_rule_is_refused_and_nothing_is_written() {
        let dir = scratch("bad");
        let path = dir.join("config.toml");
        std::fs::write(&path, COMMENTED).unwrap();
        for (s, why) in [
            (spec("", None, false), "needs an app"),
            (spec("   ", None, false), "needs an app"),
            (spec("!!", None, false), "no letter or digit"),
            (spec("zoom", Some("my calls"), false), "no spaces"),
            (spec("zoom", Some("next"), false), "next"),
            (spec("a\nb", None, false), "one line"),
        ] {
            let e = add(&path, &s).unwrap_err();
            assert!(e.contains(why), "{s:?}: {e}");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), COMMENTED);
        // A config that does not parse is never rewritten.
        let broken = "[general\nleader = \"alt\"\n";
        std::fs::write(&path, broken).unwrap();
        let e = add(&path, &spec("zoom", None, false)).unwrap_err();
        assert!(e.contains("does not parse"), "{e}");
        let e = remove(&path, "zoom").unwrap_err();
        assert!(e.contains("does not parse"), "{e}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        // Nor is one whose rules are an inline array (the block would
        // clash with it): refused by the real parser, file untouched.
        let inline = "rules = [{ app_id = \"x\", float = true }]\n";
        std::fs::write(&path, inline).unwrap();
        let e = add(&path, &spec("zoom", Some("calls"), false)).unwrap_err();
        assert!(e.contains("not written"), "{e}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), inline);
        // No temporary file left behind.
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_list_goes_where_it_can_and_a_new_rule_replaces_the_old() {
        // No [workspaces]: one is added at the end.
        let t = add_text("[general]\nleader = \"alt\"\n", &spec("zoom", None, false)).unwrap();
        assert_eq!(
            t,
            "[general]\nleader = \"alt\"\n\n[workspaces]\napp_workspaces = [\"zoom\"]\n"
        );
        // [workspaces] without the key: under its header.
        let t = add_text(
            "[workspaces] # mine\nmodel = \"shared\"\n",
            &spec("zoom", None, false),
        )
        .unwrap();
        assert_eq!(
            t,
            "[workspaces] # mine\napp_workspaces = [\"zoom\"]\nmodel = \"shared\"\n"
        );
        // A multi-line list keeps its comments and its trailing comma.
        let multi = "[workspaces]\napp_workspaces = [\n  \"zoom\", # calls\n  \"chrome\",\n]\n";
        let t = add_text(multi, &spec("ermine", None, false)).unwrap();
        assert_eq!(
            t,
            "[workspaces]\napp_workspaces = [\n  \"zoom\", # calls\n  \"chrome\", \"ermine\",\n]\n"
        );
        assert_eq!(
            cfg(&t).workspaces.app_workspaces,
            ["zoom", "chrome", "ermine"]
        );
        let (t, n) = remove_text(&t, "zoom").unwrap();
        assert_eq!(n, 1);
        assert_eq!(cfg(&t).workspaces.app_workspaces, ["chrome", "ermine"]);
        // `zoom` on a workspace of another name, then on its own: one rule
        // at a time, the last one asked for.
        let t = add_text(multi, &spec("zoom", Some("calls"), false)).unwrap();
        let c = cfg(&t);
        assert_eq!(c.workspaces.app_workspaces, ["chrome"]);
        assert_eq!(c.rules[0].workspace.as_deref(), Some("calls"));
        let t = add_text(&t, &spec("Zoom", None, false)).unwrap();
        let c = cfg(&t);
        assert!(c.rules.is_empty(), "{t}");
        assert_eq!(c.workspaces.app_workspaces, ["chrome", "Zoom"]);
        // A name with a quote is written as TOML, not broken by it.
        let t = add_text("", &spec("Bob's \"app\"", Some("bob"), false)).unwrap();
        assert_eq!(cfg(&t).rules[0].app.as_deref(), Some("Bob's \"app\""));
    }

    #[test]
    fn removing_a_rule_block_leaves_its_neighbours_and_their_comments() {
        let text = "\
[[rules]]
app = \"zoom\"
workspace = \"calls\"

# the browser
[[rules]]
app = \"chrome\"
workspace = \"web\"   # mine
follow = true

# keys follow
[keys]
preset = \"tatami\"
";
        let (t, n) = remove_text(text, "chrome").unwrap();
        assert_eq!(n, 1);
        // The comment above the block was the user's: it stays.
        assert_eq!(
            t,
            "[[rules]]\napp = \"zoom\"\nworkspace = \"calls\"\n\n# the browser\n\n# keys follow\n[keys]\npreset = \"tatami\"\n"
        );
        let (t, _) = remove_text(text, "ZOOM").unwrap();
        let c = cfg(&t);
        assert_eq!(c.rules.len(), 1);
        assert_eq!(c.rules[0].app.as_deref(), Some("chrome"));
        assert!(t.contains("# the browser\n[[rules]]"), "{t}");
    }

    #[test]
    fn a_missing_config_starts_from_the_template_and_a_link_stays_a_link() {
        let dir = scratch("missing");
        let path = dir.join("config.toml");
        add(&path, &spec("zoom", None, false)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# tatami configuration"), "{text}");
        assert_eq!(cfg(&text).workspaces.app_workspaces, ["zoom"]);
        #[cfg(unix)]
        {
            let real = dir.join("real.toml");
            std::fs::write(&real, COMMENTED).unwrap();
            let link = dir.join("link.toml");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            add(&link, &spec("chrome", None, false)).unwrap();
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            let c = cfg(&std::fs::read_to_string(&real).unwrap());
            assert_eq!(c.workspaces.app_workspaces, ["chrome"]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn list_says_when_a_name_matches_two_apps_and_when_the_daemon_is_away() {
        let c = cfg("[workspaces]\napp_workspaces = [\"zoom\"]\n");
        let running = vec![
            (Some("us.zoom.xos".to_string()), "zoom.us".to_string()),
            (Some("us.zoom.rooms".to_string()), "Zoom Rooms".to_string()),
        ];
        let l = list_text(&c, Some(&running));
        assert!(
            l.contains("matches 2 running apps: Zoom Rooms, zoom.us"),
            "{l}"
        );
        let l = list_text(&c, None);
        assert!(l.contains("tatamid did not answer"), "{l}");
        assert!(list_text(&cfg(""), None).starts_with("no rules"));
    }
}
