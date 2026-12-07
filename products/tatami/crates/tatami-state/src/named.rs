//! Layouts saved before named workspaces, brought into today's shape.
//!
//! Until 1.10.0 every monitor had its own `1`…`9`, so a desk of two
//! monitors could hold two workspaces called `1`. A name is unique across
//! the desk now, and a restore looks a saved workspace up by its name
//! alone. Every layout is put right as it is restored (`state.json`, a
//! desk, a profile, an automatic one, a hot swap's manifest), so none of
//! them has to be rewritten on disk:
//!
//! - a workspace with no window is dropped unless it is kept (made or
//!   named by hand) or its monitor was showing it;
//! - a name an earlier monitor (left to right as saved) or workspace
//!   already used is renamed: a number to the lowest number no saved
//!   workspace has, a word to `word-2`, `word-3`…; the monitor's `active`
//!   follows;
//! - a name that cannot be one any more (spaces, a `;`) is spelled with
//!   `-` in their place.
//!
//! A layout saved with unique names, as every one is from now on, comes
//! through unchanged.

use tatami_protocol::{WORKSPACE_NAME_MAX, check_workspace_name};

use crate::schema::SavedState;

/// What `migrate` changed, for the log.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Migrated {
    /// `(monitor uuid, old name, new name)`.
    pub renamed: Vec<(String, String, String)>,
    /// `(monitor uuid, name)` of empty workspaces left out.
    pub dropped: Vec<(String, String)>,
}

impl Migrated {
    pub fn is_empty(&self) -> bool {
        self.renamed.is_empty() && self.dropped.is_empty()
    }
}

/// `name` made into one a workspace can have.
fn spelled(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_whitespace() || c.is_control() || c == ';' {
                '-'
            } else {
                c
            }
        })
        .collect();
    while s.starts_with('-') {
        s.remove(0);
    }
    s.chars().take(WORKSPACE_NAME_MAX).collect()
}

/// Put `saved` into the shape of named workspaces (see the module doc).
pub fn migrate(saved: &mut SavedState) -> Migrated {
    let mut out = Migrated::default();
    // Empty ones first, so their names do not count as taken.
    for sm in &mut saved.monitors {
        let uuid = sm.uuid.clone();
        let active = sm.active.clone();
        sm.workspaces.retain(|w| {
            let empty = w.root.window_count() == 0 && w.floating.is_empty();
            let keep = !empty || w.keep || w.name == active;
            if !keep {
                out.dropped.push((uuid.clone(), w.name.clone()));
            }
            keep
        });
    }
    let all: Vec<String> = saved
        .monitors
        .iter()
        .flat_map(|m| m.workspaces.iter().map(|w| w.name.clone()))
        .collect();
    let mut taken: Vec<String> = Vec::new();
    for sm in &mut saved.monitors {
        for w in &mut sm.workspaces {
            let mut name = spelled(&w.name);
            if check_workspace_name(&name).is_err() || taken.contains(&name) {
                name = free_like(&name, &all, &taken);
            }
            if name != w.name {
                if sm.active == w.name {
                    sm.active = name.clone();
                }
                out.renamed
                    .push((sm.uuid.clone(), std::mem::take(&mut w.name), name.clone()));
                w.name = name.clone();
            }
            taken.push(name);
        }
    }
    out
}

/// A name for a clash with `base`: the lowest number neither saved nor
/// given out when `base` is a number (or no name at all), else
/// `base-2`, `base-3`…
fn free_like(base: &str, saved: &[String], taken: &[String]) -> String {
    let used = |n: &str| saved.iter().any(|s| s == n) || taken.iter().any(|t| t == n);
    if base.is_empty() || base.parse::<u64>().is_ok() || check_workspace_name(base).is_err() {
        return (1u64..)
            .map(|i| i.to_string())
            .find(|n| !used(n))
            .expect("unbounded");
    }
    (2u64..)
        .map(|i| {
            let suffix = format!("-{i}");
            let room = WORKSPACE_NAME_MAX.saturating_sub(suffix.chars().count());
            let head: String = base.chars().take(room).collect();
            format!("{head}{suffix}")
        })
        .find(|n| !used(n))
        .expect("unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{SavedMonitor, SavedNode, SavedWindow, SavedWorkspace};
    use tatami_protocol::{Layout, Rect};

    fn win(title: &str) -> SavedNode {
        SavedNode::Window {
            weight: 1.0,
            window: SavedWindow {
                bundle_id: Some("com.a".into()),
                app: "a".into(),
                title: title.into(),
                subrole: "AXStandardWindow".into(),
                pid: None,
                cg_id: None,
                size: None,
            },
        }
    }

    fn ws(name: &str, windows: &[&str]) -> SavedWorkspace {
        SavedWorkspace {
            name: name.into(),
            root: SavedNode::Container {
                layout: Layout::HTiles,
                weight: 1.0,
                ratio: None,
                children: windows.iter().map(|t| win(t)).collect(),
            },
            floating: Vec::new(),
            focused: None,
            keep: false,
        }
    }

    fn mon(uuid: &str, active: &str, workspaces: Vec<SavedWorkspace>) -> SavedMonitor {
        SavedMonitor {
            uuid: uuid.into(),
            name: uuid.into(),
            frame: Rect::new(0.0, 0.0, 100.0, 100.0),
            active: active.into(),
            workspaces,
        }
    }

    fn state(monitors: Vec<SavedMonitor>) -> SavedState {
        SavedState {
            one_window_each: false,
            version: 1,
            saved_at: String::new(),
            model: "per-monitor".into(),
            focused_monitor: None,
            monitors,
        }
    }

    fn names(s: &SavedState) -> Vec<(String, Vec<String>)> {
        s.monitors
            .iter()
            .map(|m| {
                (
                    m.active.clone(),
                    m.workspaces.iter().map(|w| w.name.clone()).collect(),
                )
            })
            .collect()
    }

    /// 1.10.0's shape: ten numbered workspaces on the left (1…9 and 10),
    /// some empty, and the right monitor's own 1, 2 and 5.
    #[test]
    fn a_ten_workspace_state_keeps_its_windows_under_unique_names() {
        let left: Vec<SavedWorkspace> = (1..=10)
            .map(|i| {
                let n = i.to_string();
                match i {
                    1 => ws(&n, &["term", "editor"]),
                    3 => ws(&n, &["chrome"]),
                    7 => ws(&n, &["mail"]),
                    _ => ws(&n, &[]),
                }
            })
            .collect();
        let right = vec![ws("1", &["slack"]), ws("2", &[]), ws("5", &["music"])];
        let mut s = state(vec![mon("L", "4", left), mon("R", "1", right)]);
        let m = migrate(&mut s);
        assert_eq!(
            names(&s),
            [
                (
                    "4".to_string(),
                    vec!["1".into(), "3".into(), "4".into(), "7".into()]
                ),
                ("2".to_string(), vec!["2".into(), "5".into()]),
            ],
            "empty ones go (the shown 4 stays); the right's 1 becomes the lowest free number"
        );
        assert_eq!(s.window_count(), 6, "no window lost");
        assert_eq!(m.renamed, [("R".into(), "1".into(), "2".into())]);
        assert_eq!(m.dropped.len(), 7, "{:?}", m.dropped);
        // Done once, it is done: a second pass changes nothing.
        assert!(migrate(&mut s).is_empty());
    }

    #[test]
    fn words_get_a_suffix_and_kept_empty_ones_stay() {
        let mut kept = ws("notes", &[]);
        kept.keep = true;
        let mut s = state(vec![
            mon("L", "web", vec![ws("web", &["a"]), kept]),
            mon("R", "web", vec![ws("web", &["b"]), ws("web-2", &["c"])]),
        ]);
        let m = migrate(&mut s);
        assert_eq!(
            names(&s),
            [
                ("web".to_string(), vec!["web".into(), "notes".into()]),
                ("web-3".to_string(), vec!["web-3".into(), "web-2".into()]),
            ]
        );
        assert!(m.dropped.is_empty());
    }

    #[test]
    fn a_name_that_cannot_be_one_is_spelled_with_dashes() {
        let mut s = state(vec![mon(
            "L",
            "my web",
            vec![ws("my web", &["a"]), ws("next", &["b"]), ws("a;b", &["c"])],
        )]);
        migrate(&mut s);
        assert_eq!(
            names(&s),
            [(
                "my-web".to_string(),
                vec!["my-web".into(), "1".into(), "a-b".into()]
            )]
        );
    }
}
