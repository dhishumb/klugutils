//! Searching any folder: the `F6` root form, path resolution (`~`,
//! relative to the current root, `..`) and the per-session list of
//! recent roots.

use std::path::{Component, Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent};
use kludge_tab_api::form::{Form, FormOutcome};

use super::filter::FilterSpec;

/// Recent roots kept per session.
pub const RECENT_ROOTS: usize = 8;

/// What a session remembers between opens of the modal: recent roots
/// and the `F7` filter form. Lives on `App` (per session), never shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSession {
    /// Most recent first, at most [`RECENT_ROOTS`].
    pub recent_roots: Vec<PathBuf>,
    pub filter: FilterSpec,
}

impl SearchSession {
    /// Put `root` at the front of the recent list (once).
    pub fn remember(&mut self, root: &Path) {
        self.recent_roots.retain(|r| r != root);
        self.recent_roots.insert(0, root.to_path_buf());
        self.recent_roots.truncate(RECENT_ROOTS);
    }
}

/// Lexically normalise `p`: `.` dropped, `..` pops (never above `/`).
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Resolve what was typed into the root form: `~` / `~/x` from `home`,
/// an absolute path as is, anything else relative to `current`; then
/// `..` / `.` folded. Must name an existing directory (one `stat`).
pub fn resolve_root(input: &str, current: &Path, home: Option<&Path>) -> Result<PathBuf, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("type a folder".into());
    }
    let raw = if s == "~" || s.starts_with("~/") {
        let Some(h) = home else {
            return Err("~ but no HOME".into());
        };
        h.join(s.trim_start_matches('~').trim_start_matches('/'))
    } else if Path::new(s).is_absolute() {
        PathBuf::from(s)
    } else {
        current.join(s)
    };
    let p = normalize(&raw);
    if p.is_dir() {
        Ok(p)
    } else {
        Err(format!("not a folder: {}", p.display()))
    }
}

/// `$HOME`, for `~`. The user's home is the same for the daemon and the
/// client (one user), unlike the cwd.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// What a key did to the root form.
#[derive(Debug, PartialEq, Eq)]
pub enum RootOutcome {
    Continue,
    Cancel,
    /// Enter on a folder that resolves.
    Set(PathBuf),
}

/// The `F6` form: one path field; `Up` / `Down` walk the recent roots.
pub struct RootForm {
    pub form: Form,
    recent: Vec<PathBuf>,
    /// Index into `recent` shown in the field, `None` = what was typed.
    cursor: Option<usize>,
    typed: String,
    /// Why the last Enter didn't take.
    pub error: Option<String>,
}

impl RootForm {
    /// A form over `current` with the session's `recent` roots.
    pub fn new(current: &Path, recent: Vec<PathBuf>) -> RootForm {
        RootForm {
            form: Form::new(format!("search root: {}", current.display()), "set").field("path", ""),
            recent,
            cursor: None,
            typed: String::new(),
            error: None,
        }
    }

    /// The field's text.
    pub fn value(&self) -> &str {
        self.form.value(0)
    }

    /// A terminal paste into the path field: what was typed, not a
    /// recent-roots pick.
    pub fn paste(&mut self, text: &str) {
        self.form.paste(text);
        self.cursor = None;
        self.error = None;
    }

    /// Handle a key; `current` / `home` resolve the path on Enter.
    pub fn handle_key(
        &mut self,
        key: &KeyEvent,
        current: &Path,
        home: Option<&Path>,
    ) -> RootOutcome {
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                if self.recent.is_empty() {
                    return RootOutcome::Continue;
                }
                if self.cursor.is_none() {
                    self.typed = self.value().to_string();
                }
                let n = self.recent.len();
                let up = key.code == KeyCode::Up;
                self.cursor = match (up, self.cursor) {
                    (true, None) => Some(0),
                    (true, Some(i)) => Some((i + 1).min(n - 1)),
                    (false, Some(0) | None) => None,
                    (false, Some(i)) => Some(i - 1),
                };
                let text = match self.cursor {
                    Some(i) => self.recent[i].display().to_string(),
                    None => self.typed.clone(),
                };
                self.form.set_value(0, &text);
                RootOutcome::Continue
            }
            _ => match self.form.handle_key(key) {
                FormOutcome::Continue => {
                    self.cursor = None;
                    self.error = None;
                    RootOutcome::Continue
                }
                FormOutcome::Cancel => RootOutcome::Cancel,
                FormOutcome::Submit => match resolve_root(self.value(), current, home) {
                    Ok(p) => RootOutcome::Set(p),
                    Err(e) => {
                        self.error = Some(e);
                        RootOutcome::Continue
                    }
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn paths_resolve_from_home_the_current_root_and_dot_dot() {
        let d = super::super::test_dir("root-resolve");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        let cur = d.join("a/b");
        assert_eq!(resolve_root("..", &cur, None).unwrap(), d.join("a"));
        assert_eq!(resolve_root("../..", &cur, None).unwrap(), d);
        assert_eq!(resolve_root("./", &d, None).unwrap(), d);
        assert_eq!(resolve_root("a/b/", &d, None).unwrap(), cur);
        assert_eq!(
            resolve_root(&d.display().to_string(), Path::new("/"), None).unwrap(),
            d
        );
        assert_eq!(
            resolve_root("~/a", Path::new("/"), Some(&d)).unwrap(),
            d.join("a")
        );
        assert_eq!(resolve_root("~", Path::new("/"), Some(&d)).unwrap(), d);
        assert!(
            resolve_root("nope", &d, None)
                .unwrap_err()
                .contains("not a folder")
        );
        assert!(resolve_root("  ", &d, None).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn recent_roots_are_most_recent_first_capped_and_walked_with_up_down() {
        let mut s = SearchSession::default();
        for i in 0..10 {
            s.remember(Path::new(&format!("/r{i}")));
        }
        s.remember(Path::new("/r5"));
        assert_eq!(s.recent_roots.len(), RECENT_ROOTS);
        assert_eq!(s.recent_roots[0], PathBuf::from("/r5"));
        assert_eq!(s.recent_roots[1], PathBuf::from("/r9"));
        assert!(!s.recent_roots.contains(&PathBuf::from("/r0")));

        let mut f = RootForm::new(Path::new("/r5"), s.recent_roots.clone());
        let cur = Path::new("/");
        f.handle_key(&key(KeyCode::Char('x')), cur, None);
        f.handle_key(&key(KeyCode::Up), cur, None);
        assert_eq!(f.value(), "/r5");
        f.handle_key(&key(KeyCode::Up), cur, None);
        assert_eq!(f.value(), "/r9");
        f.handle_key(&key(KeyCode::Down), cur, None);
        assert_eq!(f.value(), "/r5");
        f.handle_key(&key(KeyCode::Down), cur, None);
        assert_eq!(f.value(), "x", "back to what was typed");
        assert_eq!(
            f.handle_key(&key(KeyCode::Esc), cur, None),
            RootOutcome::Cancel
        );
    }
}
