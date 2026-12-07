//! Automatic profiles (`[profiles] auto_every_min`, `auto_keep`): every so
//! often the daemon files the live layout as `profiles/auto/<time>.json`
//! (`tatami_state::auto`), when it changed since the last one, and keeps
//! the newest few. Restored like any profile, from the menu's
//! "Automatic" submenu or `tatami profile restore auto/<time>`.
//!
//! One deadline, armed by `after_step` with the daemon's others; the work
//! when it comes due is one snapshot, one compare and at most one small
//! file, a few times an hour. Nothing on the hot path.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tatami_state::SavedState;

pub struct Snapshots {
    /// `profiles/`, resolved once: resolving reads the environment and
    /// the file system.
    dir: PathBuf,
    every: Option<Duration>,
    next: Option<Instant>,
    /// What the last automatic profile holds, `saved_at` left out, so an
    /// unchanged layout is not filed again (after a restart too: the
    /// newest file on disk is read once at start).
    last: Option<Vec<u8>>,
}

/// What a due tick did.
#[derive(Debug, PartialEq)]
pub enum Took {
    /// Filed as `name`; `pruned` are the automatic profiles deleted to
    /// keep the count.
    Saved {
        name: String,
        pruned: Vec<String>,
    },
    /// The layout is the one filed last time.
    Unchanged,
    /// Nothing to file: no windows, or no Accessibility (an empty layout
    /// would restore nothing and push a useful one out).
    Empty,
    Failed(String),
}

impl Snapshots {
    pub fn new(dir: PathBuf, every: Option<Duration>, now: Instant) -> Self {
        let last = tatami_state::list_auto(&dir).first().and_then(|name| {
            let path = dir.join(format!("{name}.json"));
            let mut s = tatami_state::read(&path).ok()??;
            s.saved_at.clear();
            serde_json::to_vec(&s).ok()
        });
        Snapshots {
            dir,
            every,
            next: every.map(|e| now + e),
            last,
        }
    }

    /// Follow `[profiles] auto_every_min` (a reload): a new interval
    /// starts its clock now; the same one keeps its clock.
    pub fn configure(&mut self, every: Option<Duration>, now: Instant) {
        if every != self.every {
            self.every = every;
            self.next = every.map(|e| now + e);
        }
    }

    pub fn due(&self) -> Option<Instant> {
        self.next
    }

    /// When due: file `take()`'s layout unless it is empty or unchanged,
    /// then prune to `keep`. `secs` (since the epoch) names the file.
    /// `None` when not due.
    pub fn tick(
        &mut self,
        now: Instant,
        take: impl FnOnce() -> Option<SavedState>,
        keep: usize,
        secs: u64,
    ) -> Option<Took> {
        let (every, next) = (self.every?, self.next?);
        if now < next {
            return None;
        }
        self.next = Some(now + every);
        let Some(mut state) = take().filter(|s| s.window_count() > 0) else {
            return Some(Took::Empty);
        };
        state.saved_at.clear();
        let bytes = serde_json::to_vec(&state).unwrap_or_default();
        if self.last.as_deref() == Some(bytes.as_slice()) {
            return Some(Took::Unchanged);
        }
        state.saved_at = rfc3339(secs);
        match tatami_state::save_auto(&self.dir, &state, secs) {
            Ok(name) => {
                self.last = Some(bytes);
                let pruned = tatami_state::prune_auto(&self.dir, keep);
                Some(Took::Saved { name, pruned })
            }
            Err(e) => Some(Took::Failed(e.to_string())),
        }
    }
}

/// RFC 3339 in UTC for `secs` since the epoch.
pub fn rfc3339(secs: u64) -> String {
    let [y, mo, d, h, m, s] = tatami_state::auto::utc_fields(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// `profile list`: the profiles the user named, newest first, then the
/// automatic ones, newest first, each marked with its time. The lines to
/// print and the names (what `profile restore` takes).
pub fn profile_listing(dir: &std::path::Path) -> (Vec<String>, Vec<String>) {
    let mut names: Vec<String> = tatami_state::list_profiles(dir)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let mut lines = names.clone();
    for n in tatami_state::list_auto(dir) {
        let label = tatami_state::auto_label(&n).unwrap_or_default();
        lines.push(format!("{n}  ({label})"));
        names.push(n);
    }
    (lines, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tatami_protocol::{Layout, Rect};
    use tatami_state::{SavedMonitor, SavedNode, SavedWindow, SavedWorkspace};

    const MIN: Duration = Duration::from_secs(60);
    /// 2026-12-04 20:15:30 UTC.
    const T0: u64 = 1_796_415_330;

    fn layout(titles: &[&str]) -> SavedState {
        let children = titles
            .iter()
            .map(|t| SavedNode::Window {
                weight: 1.0,
                window: SavedWindow {
                    bundle_id: Some("com.a".into()),
                    app: "A".into(),
                    title: (*t).into(),
                    subrole: String::new(),
                    pid: None,
                    cg_id: None,
                    size: None,
                },
            })
            .collect();
        SavedState {
            one_window_each: false,
            version: 1,
            saved_at: String::new(),
            model: "per-monitor".into(),
            focused_monitor: None,
            monitors: vec![SavedMonitor {
                uuid: "u".into(),
                name: "n".into(),
                frame: Rect::new(0.0, 0.0, 10.0, 10.0),
                active: "1".into(),
                workspaces: vec![SavedWorkspace {
                    name: "1".into(),
                    root: SavedNode::Container {
                        layout: Layout::HTiles,
                        weight: 1.0,
                        ratio: None,
                        children,
                    },
                    floating: Vec::new(),
                    focused: None,
                    keep: false,
                }],
            }],
        }
    }

    #[test]
    fn taken_at_the_interval_skipped_when_unchanged_and_pruned_to_the_count() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        // A profile the user named, and the unnamed `profile save` kind.
        tatami_state::save(&dir.join("work.json"), &layout(&["w"])).unwrap();
        tatami_state::save(&dir.join("auto-1796415330.json"), &layout(&["x"])).unwrap();
        let t = Instant::now();
        let mut s = Snapshots::new(dir.clone(), Some(15 * MIN), t);
        assert_eq!(s.due(), Some(t + 15 * MIN));
        assert_eq!(s.tick(t + 14 * MIN, || Some(layout(&["a"])), 3, T0), None);

        let mut at = t + 15 * MIN;
        let mut secs = T0;
        let took = s.tick(at, || Some(layout(&["a"])), 3, secs);
        assert_eq!(
            took,
            Some(Took::Saved {
                name: "auto/2026-12-04-2015".into(),
                pruned: vec![]
            })
        );
        assert_eq!(s.due(), Some(at + 15 * MIN));

        at += 15 * MIN;
        secs += 900;
        assert_eq!(
            s.tick(at, || Some(layout(&["a"])), 3, secs),
            Some(Took::Unchanged)
        );
        assert_eq!(tatami_state::list_auto(&dir).len(), 1, "nothing new filed");
        assert_eq!(s.tick(at + 15 * MIN, || None, 3, secs), Some(Took::Empty));
        at += 15 * MIN;

        for i in 0..4 {
            at += 15 * MIN;
            secs += 900;
            let title = format!("b{i}");
            let took = s.tick(at, || Some(layout(&[&title])), 3, secs);
            assert!(matches!(took, Some(Took::Saved { .. })), "{took:?}");
        }
        let auto = tatami_state::list_auto(&dir);
        assert_eq!(auto.len(), 3, "pruned to the count: {auto:?}");
        assert_eq!(auto[0], "auto/2026-12-04-2130", "newest first");
        assert!(dir.join("work.json").exists(), "a named profile stays");
        assert!(dir.join("auto-1796415330.json").exists());

        // Listed after the named ones, marked as automatic with the time.
        let (lines, names) = profile_listing(&dir);
        assert_eq!(names.len(), 5);
        assert!(names[..2].contains(&"work".to_string()));
        assert_eq!(names[2], "auto/2026-12-04-2130");
        assert_eq!(
            lines[2],
            "auto/2026-12-04-2130  (automatic, 2026-12-04 21:30 UTC)"
        );
        // A restart reads the newest back and does not file it again.
        let mut s = Snapshots::new(dir.clone(), Some(15 * MIN), at);
        assert_eq!(
            s.tick(at + 15 * MIN, || Some(layout(&["b3"])), 3, secs + 900),
            Some(Took::Unchanged)
        );
    }

    #[test]
    fn off_never_comes_due_and_a_new_interval_restarts_the_clock() {
        let tmp = tempfile::tempdir().unwrap();
        let t = Instant::now();
        let mut s = Snapshots::new(tmp.path().to_path_buf(), None, t);
        assert_eq!(s.due(), None);
        assert_eq!(s.tick(t + 600 * MIN, || Some(layout(&["a"])), 8, T0), None);
        s.configure(Some(5 * MIN), t + MIN);
        assert_eq!(s.due(), Some(t + 6 * MIN));
        s.configure(Some(5 * MIN), t + 2 * MIN);
        assert_eq!(
            s.due(),
            Some(t + 6 * MIN),
            "the same interval keeps its clock"
        );
    }
}
