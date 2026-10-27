//! Sessions: the open tabs saved to `~/.ermine/sessions/<name>.toml` and restored later.
//! TOML rather than qutebrowser's YAML (same information; an importer can come later).

use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    /// The first (or only) window's tabs.
    pub tabs: Vec<SessionTab>,
    pub current: usize,
    /// Further windows (`[[windows]]`), each with its own tabs; private windows are never saved.
    pub windows: Vec<SessionWindow>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionWindow {
    pub tabs: Vec<SessionTab>,
    pub current: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
}

pub fn dir() -> PathBuf {
    crate::ermine_dir().join("sessions")
}

pub fn path(name: &str) -> PathBuf {
    dir().join(format!("{name}.toml"))
}

/// Session names are file stems: no separators, no hidden files.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
}

pub fn list() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("toml"))
                .then(|| p.file_stem()?.to_str().map(str::to_string))
                .flatten()
        })
        .collect();
    names.sort();
    names
}

pub fn exists(name: &str) -> bool {
    path(name).is_file()
}

/// The session as TOML text (what `save` writes, minus the header comment).
pub fn to_text(session: &Session) -> String {
    let mut doc = toml::Table::new();
    doc.insert(
        "current".into(),
        toml::Value::Integer(session.current as i64),
    );
    let tabs = tabs_to_toml(&session.tabs);
    doc.insert("tabs".into(), toml::Value::Array(tabs));
    if !session.windows.is_empty() {
        let windows: Vec<toml::Value> = session
            .windows
            .iter()
            .map(|w| {
                let mut t = toml::Table::new();
                t.insert("current".into(), toml::Value::Integer(w.current as i64));
                t.insert("tabs".into(), toml::Value::Array(tabs_to_toml(&w.tabs)));
                toml::Value::Table(t)
            })
            .collect();
        doc.insert("windows".into(), toml::Value::Array(windows));
    }
    toml::to_string(&doc).unwrap_or_default()
}

pub fn save(name: &str, session: &Session) -> std::io::Result<()> {
    std::fs::create_dir_all(dir())?;
    let text = format!(
        "# Ermine session: {} tab(s). Restore with :session-load {name}\n{}",
        session.tabs.len(),
        to_text(session)
    );
    // Write then rename so a crash never leaves a half-written session.
    let tmp = path(&format!(".{name}.tmp"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path(name))
}

fn tabs_to_toml(tabs: &[SessionTab]) -> Vec<toml::Value> {
    tabs.iter()
        .map(|t| {
            let mut tab = toml::Table::new();
            tab.insert("url".into(), toml::Value::String(t.url.clone()));
            tab.insert("title".into(), toml::Value::String(t.title.clone()));
            if t.pinned {
                tab.insert("pinned".into(), toml::Value::Boolean(true));
            }
            toml::Value::Table(tab)
        })
        .collect()
}

fn tabs_from_toml(v: Option<&toml::Value>) -> Vec<SessionTab> {
    v.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_table())
                .map(|t| SessionTab {
                    url: t
                        .get("url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    title: t
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    pinned: t.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false),
                })
                .filter(|t| !t.url.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn load(name: &str) -> Result<Session, String> {
    let text = std::fs::read_to_string(path(name)).map_err(|e| format!("Session {name}: {e}"))?;
    let doc: toml::Table = toml::from_str(&text).map_err(|e| format!("Session {name}: {e}"))?;
    let current = doc
        .get("current")
        .and_then(|v| v.as_integer())
        .unwrap_or(0)
        .max(0) as usize;
    let tabs = tabs_from_toml(doc.get("tabs"));
    let windows = doc
        .get("windows")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|w| w.as_table())
                .map(|w| SessionWindow {
                    tabs: tabs_from_toml(w.get("tabs")),
                    current: w
                        .get("current")
                        .and_then(|v| v.as_integer())
                        .unwrap_or(0)
                        .max(0) as usize,
                })
                .filter(|w| !w.tabs.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(Session {
        tabs,
        current,
        windows,
    })
}

pub fn delete(name: &str) -> std::io::Result<()> {
    std::fs::remove_file(path(name))
}
