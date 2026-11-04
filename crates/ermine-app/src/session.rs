//! Sessions: the open tabs saved to `~/.ermine/sessions/<name>.toml` and restored later.
//! TOML rather than qutebrowser's YAML (same information; an importer can come later).
//!
//! A tab with one pane is written as before panes existed (`url`, `title`, `pinned`), so
//! older sessions load unchanged and older Ermines read newer sessions as the focused
//! pane of every tab. A tab with more panes (or a named pane) adds `panes = [{url, title,
//! name}]`, `focused`, `layout`, `ratio` and `masters`; `url`/`title` stay the focused
//! pane's.
//!
//! Since 1.4 each window also records its place on screen (`geometry = {x, y, width,
//! height}`: the outer position and the inner size in logical pixels), for the first
//! window at the top level and for the others in their `[[windows]]` entry. Files without
//! it load as before, and older Ermines ignore it.

use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    /// The first (or only) window's tabs.
    pub tabs: Vec<SessionTab>,
    pub current: usize,
    /// Further windows (`[[windows]]`), each with its own tabs; private windows are never saved.
    pub windows: Vec<SessionWindow>,
    /// Where the first window was.
    pub geometry: Option<Geometry>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionWindow {
    pub tabs: Vec<SessionTab>,
    pub current: usize,
    pub geometry: Option<Geometry>,
}

impl Session {
    /// The session's windows as saved: the active one first, then the others.
    pub fn all_windows(&self) -> Vec<SessionWindow> {
        let first = SessionWindow {
            tabs: self.tabs.clone(),
            current: self.current,
            geometry: self.geometry,
        };
        std::iter::once(first)
            .chain(self.windows.iter().cloned())
            .collect()
    }

    /// How a restore that replaces every window opens them, `(here, new)`: the window at
    /// hand takes the second saved window (the first that was not active), the rest open
    /// as new windows in their saved order and the active one last, since every new window
    /// becomes the active one (X11 window managers agree with nothing else). The shell
    /// lists and saves its windows as the active one, then the others in the order they
    /// were opened (`Shell::others_in_order`, by window id), so the restored windows list,
    /// and save again, as they were saved. Taking the last saved window here, and listing
    /// the others in the order of `Shell::others` (which every activation reshuffles),
    /// moved the windows around with every restore of three or more.
    pub fn restore_order(&self) -> (SessionWindow, Vec<SessionWindow>) {
        let mut all = self.all_windows();
        if all.len() == 1 {
            return (all.remove(0), Vec::new());
        }
        let active = all.remove(0);
        let here = all.remove(0);
        all.push(active);
        (here, all)
    }
}

/// A window's outer position and inner size, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Geometry {
    fn to_toml(self) -> toml::Value {
        let mut t = toml::Table::new();
        t.insert("x".into(), toml::Value::Integer(self.x.into()));
        t.insert("y".into(), toml::Value::Integer(self.y.into()));
        t.insert("width".into(), toml::Value::Integer(self.width.into()));
        t.insert("height".into(), toml::Value::Integer(self.height.into()));
        toml::Value::Table(t)
    }

    /// `{x, y, width, height}` with every value in range, else nothing: a hand-edited
    /// file must not make a window zero-sized or put it light years away.
    fn from_toml(v: Option<&toml::Value>) -> Option<Geometry> {
        let t = v?.as_table()?;
        let int = |k: &str, lo: i64, hi: i64| {
            t.get(k)
                .and_then(|v| v.as_integer())
                .filter(|n| (lo..=hi).contains(n))
        };
        Some(Geometry {
            x: int("x", -100_000, 100_000)? as i32,
            y: int("y", -100_000, 100_000)? as i32,
            width: int("width", 100, 100_000)? as u32,
            height: int("height", 100, 100_000)? as u32,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionTab {
    /// The focused pane's URL and title.
    pub url: String,
    pub title: String,
    pub pinned: bool,
    /// The tab's name (`tab-rename`).
    pub name: Option<String>,
    /// Every pane in dwm order; empty for a tab with a single unnamed pane.
    pub panes: Vec<SessionPane>,
    /// Index of the focused pane in `panes`.
    pub focused: usize,
    /// `tile` or `monocle`; `None` takes `panes.layout`.
    pub layout: Option<String>,
    pub ratio: Option<f64>,
    pub masters: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionPane {
    pub url: String,
    pub title: String,
    pub name: Option<String>,
}

impl SessionTab {
    /// A tab with one pane showing `url`.
    pub fn single(url: &str) -> Self {
        SessionTab {
            url: url.to_string(),
            ..Default::default()
        }
    }

    /// The panes to open: `panes`, or the single pane `url`/`title` describe.
    pub fn pane_list(&self) -> Vec<SessionPane> {
        if self.panes.is_empty() {
            vec![SessionPane {
                url: self.url.clone(),
                title: self.title.clone(),
                name: None,
            }]
        } else {
            self.panes.clone()
        }
    }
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
    if let Some(g) = session.geometry {
        doc.insert("geometry".into(), g.to_toml());
    }
    if !session.windows.is_empty() {
        let windows: Vec<toml::Value> = session
            .windows
            .iter()
            .map(|w| {
                let mut t = toml::Table::new();
                t.insert("current".into(), toml::Value::Integer(w.current as i64));
                t.insert("tabs".into(), toml::Value::Array(tabs_to_toml(&w.tabs)));
                if let Some(g) = w.geometry {
                    t.insert("geometry".into(), g.to_toml());
                }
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
            if let Some(name) = &t.name {
                tab.insert("name".into(), toml::Value::String(name.clone()));
            }
            if !t.panes.is_empty() {
                let panes = t
                    .panes
                    .iter()
                    .map(|p| {
                        let mut pane = toml::Table::new();
                        pane.insert("url".into(), toml::Value::String(p.url.clone()));
                        pane.insert("title".into(), toml::Value::String(p.title.clone()));
                        if let Some(name) = &p.name {
                            pane.insert("name".into(), toml::Value::String(name.clone()));
                        }
                        toml::Value::Table(pane)
                    })
                    .collect();
                tab.insert("panes".into(), toml::Value::Array(panes));
                tab.insert("focused".into(), toml::Value::Integer(t.focused as i64));
            }
            if let Some(layout) = &t.layout {
                tab.insert("layout".into(), toml::Value::String(layout.clone()));
            }
            if let Some(ratio) = t.ratio {
                tab.insert("ratio".into(), toml::Value::Float(ratio));
            }
            if let Some(masters) = t.masters {
                tab.insert("masters".into(), toml::Value::Integer(masters as i64));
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
                .map(tab_from_toml)
                .filter(|t| !t.url.is_empty() || !t.panes.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn str_of(t: &toml::Table, key: &str) -> Option<String> {
    t.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn tab_from_toml(t: &toml::Table) -> SessionTab {
    let panes: Vec<SessionPane> = t
        .get("panes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p.as_table())
                .map(|p| SessionPane {
                    url: str_of(p, "url").unwrap_or_default(),
                    title: str_of(p, "title").unwrap_or_default(),
                    name: str_of(p, "name"),
                })
                .filter(|p| !p.url.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let focused = t
        .get("focused")
        .and_then(|v| v.as_integer())
        .unwrap_or(0)
        .clamp(0, panes.len().saturating_sub(1) as i64) as usize;
    let mut tab = SessionTab {
        url: str_of(t, "url").unwrap_or_default(),
        title: str_of(t, "title").unwrap_or_default(),
        pinned: t.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false),
        name: str_of(t, "name"),
        panes,
        focused,
        layout: str_of(t, "layout"),
        ratio: t
            .get("ratio")
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))),
        masters: t
            .get("masters")
            .and_then(|v| v.as_integer())
            .map(|m| m.max(1) as usize),
    };
    // A hand-edited file may give only `panes`: the focused one is the tab's URL.
    if tab.url.is_empty()
        && let Some(p) = tab.panes.get(tab.focused)
    {
        tab.url = p.url.clone();
        tab.title = p.title.clone();
    }
    tab
}

pub fn load(name: &str) -> Result<Session, String> {
    let text = std::fs::read_to_string(path(name)).map_err(|e| format!("Session {name}: {e}"))?;
    from_text(&text).map_err(|e| format!("Session {name}: {e}"))
}

/// Parse a session file's text (what `to_text` writes, or any older version of it).
pub fn from_text(text: &str) -> Result<Session, String> {
    let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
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
                    geometry: Geometry::from_toml(w.get("geometry")),
                })
                .filter(|w| !w.tabs.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(Session {
        tabs,
        current,
        windows,
        geometry: Geometry::from_toml(doc.get("geometry")),
    })
}

pub fn delete(name: &str) -> std::io::Result<()> {
    std::fs::remove_file(path(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file written by 0.25 (one URL per tab) loads as single-pane tabs.
    #[test]
    fn old_sessions_load_as_single_panes() {
        let s = from_text(
            "current = 1\n[[tabs]]\nurl = \"https://a.example/\"\ntitle = \"A\"\n\
             [[tabs]]\nurl = \"ermine://start\"\ntitle = \"Start\"\npinned = true\n",
        )
        .unwrap();
        assert_eq!(s.current, 1);
        assert_eq!(s.tabs.len(), 2);
        assert!(
            s.tabs
                .iter()
                .all(|t| t.panes.is_empty() && t.layout.is_none())
        );
        assert_eq!(s.tabs[1].pane_list().len(), 1);
        assert_eq!(s.tabs[1].pane_list()[0].url, "ermine://start");
        assert!(s.tabs[1].pinned);
    }

    /// A restore lists the windows as they were saved, active one first, for any number of
    /// windows: `restore_order` opens them, `listed` is how the shell then lists them
    /// (the window opened last is the active one, the others follow in the order they
    /// were opened).
    #[test]
    fn restore_keeps_the_window_order() {
        fn listed(here: SessionWindow, new: Vec<SessionWindow>) -> Vec<SessionWindow> {
            let mut opened: Vec<SessionWindow> = std::iter::once(here).chain(new).collect();
            let active = opened.pop().unwrap();
            std::iter::once(active).chain(opened).collect()
        }
        let window = |n: usize| SessionWindow {
            tabs: (0..n)
                .map(|i| SessionTab::single(&format!("https://{n}.{i}/")))
                .collect(),
            current: n - 1,
            geometry: None,
        };
        for count in 1..=5 {
            let saved: Vec<SessionWindow> = (1..=count).map(window).collect();
            let s = Session {
                tabs: saved[0].tabs.clone(),
                current: saved[0].current,
                windows: saved[1..].to_vec(),
                geometry: None,
            };
            assert_eq!(s.all_windows(), saved);
            let (here, new) = s.restore_order();
            assert_eq!(listed(here, new), saved, "{count} windows");
        }
    }

    /// Hand-edited or hostile files fail or load something sane; nothing panics.
    #[test]
    fn hostile_sessions() {
        for text in [
            "",
            "current = -5\n[[tabs]]\nurl = \"x\"",
            "current = 9223372036854775807\n[[tabs]]\nurl = \"x\"",
            "tabs = 3",
            "[[tabs]]\nurl = 1\ntitle = []\npinned = \"yes\"",
            "[[tabs]]\nurl = \"a\"\npanes = [{url = \"b\"}, 7, {}]\nfocused = -3",
            "[[tabs]]\nurl = \"a\"\npanes = [{url = \"b\"}]\nfocused = 99999999999",
            "[[tabs]]\nurl = \"a\"\npanes = [{url = \"b\"}, {url = \"c\"}]\nratio = nan\nmasters = -1",
            "[[tabs]]\nurl = \"a\"\npanes = []\nlayout = \"bogus\"\nratio = inf",
            "[[windows]]\ncurrent = -1\ntabs = [{url = \"a\"}]\n[[windows]]\ntabs = 5",
            "geometry = 3\n[[tabs]]\nurl = \"a\"",
            "geometry = {x = 1, y = 2, width = 0, height = -4}\n[[tabs]]\nurl = \"a\"",
            "[[tabs]]\nurl = \"a\"\n[[windows]]\ngeometry = {x = 9e99}\ntabs = [{url = \"b\"}]",
            "[[tabs]\nurl = ",
        ] {
            if let Ok(s) = from_text(text) {
                for t in s.tabs.iter().chain(s.windows.iter().flat_map(|w| &w.tabs)) {
                    let panes = t.pane_list();
                    assert!(panes.is_empty() || t.focused < panes.len(), "{text:?}");
                }
            }
        }
    }

    #[test]
    fn panes_round_trip() {
        let tab = SessionTab {
            url: "https://b.example/".into(),
            title: "B".into(),
            pinned: false,
            name: Some("work".into()),
            panes: vec![
                SessionPane {
                    url: "https://a.example/".into(),
                    title: "A".into(),
                    name: None,
                },
                SessionPane {
                    url: "https://b.example/".into(),
                    title: "B".into(),
                    name: Some("docs".into()),
                },
            ],
            focused: 1,
            layout: Some("monocle".into()),
            ratio: Some(0.6),
            masters: Some(2),
        };
        let session = Session {
            tabs: vec![tab, SessionTab::single("ermine://start")],
            current: 0,
            windows: vec![SessionWindow {
                tabs: vec![SessionTab::single("https://c.example/")],
                current: 0,
                geometry: Some(Geometry {
                    x: -1280,
                    y: 40,
                    width: 1200,
                    height: 800,
                }),
            }],
            geometry: Some(Geometry {
                x: 10,
                y: 25,
                width: 900,
                height: 700,
            }),
        };
        let text = to_text(&session);
        assert_eq!(from_text(&text).unwrap(), session, "{text}");
        // The single-pane tab is written the old way.
        assert_eq!(text.matches("[[tabs.panes]]").count(), 2, "{text}");
    }

    /// Geometry is optional, and a value out of range drops it, not the session.
    #[test]
    fn geometry_is_optional_and_checked() {
        let s = from_text("[[tabs]]\nurl = \"a\"\n").unwrap();
        assert_eq!(s.geometry, None);
        let s = from_text(
            "geometry = {x = -50, y = 0, width = 800, height = 600}\n[[tabs]]\nurl = \"a\"\n\
             [[windows]]\ngeometry = {x = 1, y = 2, width = 50, height = 600}\n\
             tabs = [{url = \"b\"}]\n",
        )
        .unwrap();
        assert_eq!(
            s.geometry,
            Some(Geometry {
                x: -50,
                y: 0,
                width: 800,
                height: 600
            })
        );
        assert_eq!(s.windows.len(), 1);
        assert_eq!(s.windows[0].geometry, None, "width 50 is out of range");
    }
}
