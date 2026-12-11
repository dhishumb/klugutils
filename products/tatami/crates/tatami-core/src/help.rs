//! The key help on the sheet (`alt+/`), drawn from `tatami_help`'s topics
//! the way Kludge draws its `?`: the topics down the left with their
//! counts (Here first, the place it was opened from), the selected
//! topic's keys beside them. Left/Right (and Tab, Up/Down) switch topic;
//! typing filters every topic at once, each hit under its topic; Esc
//! clears the filter, then closes (`klug_help::HelpNav`). The keys the
//! view answers are a table here ([`HELP_KEYS`]) that the handler
//! (`reactor/help.rs`) and the hint both read.

use klug_help::{Help, HelpNav, Visible};
use tatami_keymap::{KeyName, Keymap};
use tatami_protocol::Action;

use crate::platform::{OverlayContent, OverlayRow};

/// The right-hand text is cut here.
const DESC_MAX: usize = 96;

/// The key column of the right-hand rows is as wide as the widest key
/// shown, up to this; a longer key pushes its own text along.
const KEY_COL_MAX: usize = 20;

/// A topic's name on the left is cut here.
const TOPIC_MAX: usize = 24;

/// What a key does in the help view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpAct {
    NextTopic,
    PrevTopic,
    /// Esc: clear the filter, else close.
    Clear,
    /// Enter: close.
    Close,
    /// Backspace: the filter's last letter goes.
    Edit,
    /// A character (Space too) is filter text.
    Type,
    /// Anything else: nothing.
    Nothing,
}

/// The help view's keys (no ctrl or cmd reaches it; with the leader held
/// the key closes it and goes on as a chord): what each does, its keys,
/// and its word on the hint line. Shift+Tab steps back.
pub const HELP_KEYS: &[(HelpAct, &[KeyName], &str, &str)] = &[
    (
        HelpAct::PrevTopic,
        &[KeyName::Left, KeyName::Up],
        "←↑ ⇧Tab",
        "",
    ),
    (
        HelpAct::NextTopic,
        &[KeyName::Right, KeyName::Down, KeyName::Tab],
        "→↓ Tab",
        "topic",
    ),
    (HelpAct::Type, &[KeyName::Space], "type", "filter"),
    (HelpAct::Edit, &[KeyName::Backspace], "⌫", "edit"),
    (HelpAct::Clear, &[KeyName::Escape], "Esc", "clear"),
    (HelpAct::Close, &[KeyName::Enter], "Enter", "close"),
];

/// What `key` (with shift or not) does in the help view.
pub fn help_act(key: KeyName, shift: bool) -> HelpAct {
    if key == KeyName::Tab && shift {
        return HelpAct::PrevTopic;
    }
    if let KeyName::Char(_) = key {
        return HelpAct::Type;
    }
    HELP_KEYS
        .iter()
        .find(|(_, keys, _, _)| keys.contains(&key))
        .map_or(HelpAct::Nothing, |e| e.0)
}

/// The help view's hint, from [`HELP_KEYS`]: `←→ topic  type filter  Esc
/// close`, and while a filter is typed `… ⌫ edit  Esc clear`.
fn hint(filtering: bool) -> String {
    let first = |a: HelpAct| {
        HELP_KEYS
            .iter()
            .find(|e| e.0 == a)
            .and_then(|e| e.1.first())
            .map(|k| tatami_help::tables::key_glyph(*k))
            .unwrap_or_default()
    };
    let mut v: Vec<String> = vec![format!(
        "{}{} topic",
        first(HelpAct::PrevTopic),
        first(HelpAct::NextTopic)
    )];
    for (act, _, key, word) in HELP_KEYS {
        match act {
            HelpAct::PrevTopic | HelpAct::NextTopic | HelpAct::Close => {}
            HelpAct::Edit if !filtering => {}
            HelpAct::Clear if !filtering => v.push(format!("{key} close")),
            _ => v.push(format!("{key} {word}")),
        }
    }
    v.join("  ")
}

/// The help while it is open: the whole help, built once on open, and
/// where it is (topic, filter).
pub struct HelpView {
    pub help: Help,
    pub nav: HelpNav,
}

impl HelpView {
    /// The help for `km`, opened on `here` (a topic; see
    /// `tatami_help::here`).
    pub fn new(km: &Keymap<Action>, leader: &str, here: &str) -> Self {
        Self {
            help: tatami_help::build(km, leader),
            nav: HelpNav::new(Some(here)),
        }
    }

    pub fn content(&self) -> OverlayContent {
        content(&self.help, &self.nav)
    }
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

/// The left column: each topic, the selected one marked, its count.
fn topic_lines(v: &Visible<'_>) -> Vec<String> {
    v.topics
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mark = if v.topic == Some(i) { "▶" } else { " " };
            let name = cut(&t.title, TOPIC_MAX);
            format!("{mark} {name:<TOPIC_MAX$} {:>3}", t.count)
        })
        .collect()
}

/// The right column: the selected topic's keys, or each hit under its
/// topic.
fn key_lines(v: &Visible<'_>, filtering: bool) -> Vec<String> {
    let w = v
        .rows
        .iter()
        .map(|h| tatami_help::shown(&h.row.keys).chars().count())
        .filter(|&n| n <= KEY_COL_MAX)
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    let mut at: Option<&str> = None;
    for h in &v.rows {
        if filtering && at != Some(h.topic.as_str()) {
            out.push(h.topic.clone());
            at = Some(&h.topic);
        }
        let indent = if filtering { "  " } else { "" };
        out.push(format!(
            "{indent}{:<w$}  {}",
            tatami_help::shown(&h.row.keys),
            tatami_help::shown(&h.row.what)
        ));
    }
    if out.is_empty() {
        out.push("no key matches; ⌫ edits, Esc clears".into());
    }
    out
}

/// The sheet: the topics on the left (as the rows' keys, in the key
/// colour), the keys on the right; one column of lines.
pub fn content(help: &Help, nav: &HelpNav) -> OverlayContent {
    let v = nav.visible(help);
    let filtering = nav.filtering();
    let left = topic_lines(&v);
    let right = key_lines(&v, filtering);
    let n = left.len().max(right.len());
    let rows = (0..n)
        .map(|i| OverlayRow {
            dim: false,
            key: left.get(i).cloned().unwrap_or_default(),
            desc: right.get(i).cloned().unwrap_or_default(),
            prefix: false,
            command: Vec::new(),
        })
        .collect();
    let title = if filtering {
        let n = v.rows.len();
        format!(
            "keys: {}  ({n} match{})",
            nav.filter,
            if n == 1 { "" } else { "es" }
        )
    } else {
        "keys".to_string()
    };
    OverlayContent {
        title,
        exit_hint: hint(filtering),
        rows,
        columns: None,
        max_desc: Some(DESC_MAX),
        list: true,
        info: None,
        line: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tatami_config::Config;
    use tatami_help::{Place, here};

    fn keymap() -> Keymap<Action> {
        Config::default().keymap().0
    }

    fn lines(c: &OverlayContent) -> Vec<String> {
        let (runs, _) = crate::sheet::compose(c, 200, 60);
        let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn it_opens_on_here_with_the_topics_beside_their_keys() {
        let km = keymap();
        let v = HelpView::new(&km, "alt", &here(&km, Place::Normal));
        let c = v.content();
        assert_eq!(c.title, "keys");
        assert_eq!(c.exit_hint, "←→ topic  type filter  Esc close");
        let l = lines(&c);
        assert!(l[1].starts_with("▶ Here: windows"), "{l:#?}");
        assert!(l[1].contains("alt+h/j/k/l"), "{l:#?}");
        assert!(l.iter().any(|x| x.contains("  alt+m  move ")), "{l:#?}");
        // Opened in a mode: that mode's keys first.
        let v = HelpView::new(&km, "alt", &here(&km, Place::Mode("resize")));
        let l = lines(&v.content());
        assert!(l[1].starts_with("▶ Here: alt+r  resize"), "{l:#?}");
        assert!(l[1].contains("h/j/k/l  resize: narrower"), "{l:#?}");
        // Nothing is cut.
        assert!(l.iter().all(|x| !x.ends_with('…')), "{l:#?}");
    }

    #[test]
    fn topics_switch_and_a_filter_spans_them() {
        let km = keymap();
        let mut v = HelpView::new(&km, "alt", &here(&km, Place::Overview));
        let first = v.content();
        assert!(lines(&first)[1].starts_with("▶ Here: alt+o  overview"));
        v.nav.next_topic(&v.help);
        let l = lines(&v.content());
        assert!(
            l.iter().any(|x| x.starts_with("▶ Type")),
            "the next topic is selected: {l:#?}"
        );
        v.nav.prev_topic(&v.help);
        assert_eq!(v.content(), first);
        v.nav.type_str("upgrade");
        let c = v.content();
        assert_eq!(c.title, "keys: upgrade  (1 match)");
        assert!(c.exit_hint.contains("⌫ edit"));
        let right: Vec<&str> = c.rows.iter().map(|r| r.desc.as_str()).collect();
        assert_eq!(
            right[..2],
            [
                "alt+s  service",
                "  u  upgrade in place to the installed tatamid"
            ]
        );
        v.nav.type_str("zzqx");
        assert!(v.content().rows[0].desc.starts_with("no key matches"));
        assert_eq!(v.nav.clear_or_close(), klug_help::Escape::Cleared);
        assert_eq!(v.content(), first);
    }

    #[test]
    fn the_hint_names_the_keys_the_handler_answers() {
        for (act, keys, _, _) in HELP_KEYS {
            for k in *keys {
                assert_eq!(help_act(*k, false), *act, "{k:?}");
            }
        }
        assert_eq!(help_act(KeyName::Tab, true), HelpAct::PrevTopic);
        assert_eq!(help_act(KeyName::Char('q'), false), HelpAct::Type);
        assert_eq!(help_act(KeyName::Home, false), HelpAct::Nothing);
    }
}
