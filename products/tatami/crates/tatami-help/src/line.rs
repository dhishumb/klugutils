//! The one-line sheets: holding the leader, and a mode's sheet. Level 0
//! of the drill-down: one line that never wraps and never drops a key.
//!
//! A [`SheetLine`] is a list of screens (a topic's label and its
//! entries), a step (which page of which screen is up) and the tail
//! (`alt+] next  alt+/ keys`). [`pages`] lays every screen out at a
//! width with [`klug_help::one_line`]: what does not fit one line goes
//! to the next page (`... 1/3`), never cut. The step key walks the pages
//! of all the screens in order, wrapping, so holding `alt` and pressing
//! `alt+]` goes from the topics to the windows keys, page by page, then
//! layout, and on through every mode's keys.
//!
//! The width is the backend's (`sheet::compose` is given it), so the
//! reactor keeps only a step count, and the pages are worked out where
//! the line is drawn.

use klug_help::{Help, Hint, HintLine, SEP, one_line};
use tatami_keymap::{KeyChord, KeyName, Keymap, Level, Mods};
use tatami_protocol::Action;

use crate::{Keys, heading_topics, help_chord, mode_topic, overview_chord, shown};

/// One topic on the line: its label (`windows:`; empty for the topics
/// themselves) and its entries.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LineScreen {
    pub label: String,
    pub entries: Vec<Hint>,
}

/// A one-line sheet: its screens, which page is up, and its tail.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SheetLine {
    pub screens: Vec<LineScreen>,
    /// The page to show, counted over every screen's pages; it wraps,
    /// and a negative step counts back from the last.
    pub step: isize,
    /// The step key, shown before the tail when there is more than one
    /// page (`alt+] next`).
    pub more: Option<Hint>,
    /// Always at the right end (`Esc back  alt+/ keys`).
    pub tail: Vec<Hint>,
}

/// One page as it is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinePage {
    /// Which screen it belongs to.
    pub screen: usize,
    /// The screen's label, or empty when the width has no room for it.
    pub label: String,
    /// The entries as laid out (an entry too wide for any page shows its
    /// key alone), and the line [`one_line`] made of them.
    pub entries: Vec<Hint>,
    pub line: HintLine,
    /// The tail as shown: the step key (when shown), then the tail.
    pub tail: Vec<Hint>,
}

impl LinePage {
    /// The whole line: the label, then the entries, the page marker and
    /// the tail.
    pub fn text(&self) -> String {
        if self.label.is_empty() {
            self.line.text.clone()
        } else if self.line.text.is_empty() {
            self.label.clone()
        } else {
            format!("{}{SEP}{}", self.label, self.line.text)
        }
    }
}

fn width(s: &str) -> usize {
    s.chars().count()
}

/// How much a layout gives up to fit: the label, the step key, words.
#[derive(Clone, Copy)]
struct Fit {
    label: bool,
    more: bool,
    keys_only: bool,
}

/// The tail as one hint for [`one_line`]: its entries two spaces apart.
fn tail_hint(tail: &[Hint]) -> Hint {
    let text: Vec<String> = tail.iter().map(Hint::text).collect();
    Hint::new("", &text.join(SEP))
}

/// Every page of every screen at `fit`, and how many entries are on no
/// page.
fn lay(l: &SheetLine, width_max: usize, fit: Fit) -> (Vec<LinePage>, usize) {
    let mut tail: Vec<Hint> = Vec::new();
    if fit.more
        && let Some(m) = &l.more
    {
        tail.push(m.clone());
    }
    tail.extend(l.tail.iter().cloned());
    let th = tail_hint(&tail);
    let mut out = Vec::new();
    let mut dropped = 0;
    for (i, s) in l.screens.iter().enumerate() {
        let label = if fit.label {
            s.label.clone()
        } else {
            String::new()
        };
        let room = if label.is_empty() {
            width_max
        } else {
            width_max.saturating_sub(width(&label) + width(SEP))
        };
        let mut entries = s.entries.clone();
        let mut first = one_line(&entries, room, Some(&th), 0);
        if fit.keys_only && !first.dropped.is_empty() {
            for &d in &first.dropped {
                if !entries[d].key.is_empty() {
                    entries[d].word.clear();
                }
            }
            first = one_line(&entries, room, Some(&th), 0);
        }
        dropped += first.dropped.len();
        for p in 0..first.pages {
            out.push(LinePage {
                screen: i,
                label: label.clone(),
                line: one_line(&entries, room, Some(&th), p),
                entries: entries.clone(),
                tail: tail.clone(),
            });
        }
    }
    (out, dropped)
}

/// Every page of `l` at `width_max` columns, in step order. The label,
/// the step key and the words of an entry too wide for the line are
/// given up, in that order of preference reversed, only as far as needed
/// for every entry to be on a page: first an entry's words (its key
/// stays), then the labels, then the step key. One screen that fits one
/// line shows no step key at all.
pub fn pages(l: &SheetLine, width_max: usize) -> Vec<LinePage> {
    if l.screens.len() == 1 {
        let (p, dropped) = lay(
            l,
            width_max,
            Fit {
                label: true,
                more: false,
                keys_only: false,
            },
        );
        if p.len() == 1 && dropped == 0 {
            return p;
        }
    }
    let fits = [
        Fit {
            label: true,
            more: true,
            keys_only: false,
        },
        Fit {
            label: true,
            more: true,
            keys_only: true,
        },
        Fit {
            label: false,
            more: true,
            keys_only: true,
        },
        Fit {
            label: false,
            more: false,
            keys_only: true,
        },
    ];
    let mut last = Vec::new();
    for fit in fits {
        let (p, dropped) = lay(l, width_max, fit);
        if dropped == 0 {
            return p;
        }
        last = p;
    }
    last
}

/// The page `l.step` picks at `width_max`.
pub fn page(l: &SheetLine, width_max: usize) -> Option<LinePage> {
    let mut all = pages(l, width_max);
    if all.is_empty() {
        return None;
    }
    let i = l.step.rem_euclid(all.len() as isize) as usize;
    Some(all.swap_remove(i))
}

/// The keys that step the line, next and back, at `level`: at the top,
/// the first pair of `alt+]`/`alt+[`, `alt+.`/`alt+,`, `alt+'`/`alt+;`
/// (with the keymap's leader) that the keymap leaves unbound; in a mode,
/// Tab/shift+Tab or `]`/`[` unbound in the mode, with or without the
/// leader. A passthrough mode gives its unbound keys to the app, so it
/// has none. Bound keys keep their bindings: the step keys are only ever
/// keys that did nothing for Tatami.
pub fn step_keys(km: &Keymap<Action>, level: &Level) -> Option<(KeyChord, KeyChord)> {
    let leader = km.leader();
    let ch = |c: char, m: Mods| KeyChord::new(KeyName::Char(c), m);
    match level {
        Level::Top => [(']', '['), ('.', ','), ('\'', ';')]
            .into_iter()
            .map(|(n, p)| (ch(n, leader), ch(p, leader)))
            .find(|(n, p)| km.lookup_direct(n).is_none() && km.lookup_direct(p).is_none()),
        Level::Mode(m) => {
            if km.is_passthrough(m) {
                return None;
            }
            let mm = km.mode(m)?;
            let free = |c: &KeyChord| {
                let other = if c.mods.contains(leader) {
                    c.mods.without(leader)
                } else {
                    c.mods.union(leader)
                };
                mm.get(c).is_none() && mm.get(&KeyChord::new(c.key, other)).is_none()
            };
            [
                (
                    KeyChord::new(KeyName::Tab, Mods::NONE),
                    KeyChord::new(KeyName::Tab, Mods::SHIFT),
                ),
                (ch(']', Mods::NONE), ch('[', Mods::NONE)),
            ]
            .into_iter()
            .find(|(n, p)| free(n) && free(p))
        }
    }
}

/// Which way `chord` steps the line at `level`: 1, -1, or 0 (not a step
/// key). A mode key answers with or without the leader.
pub fn step_of(km: &Keymap<Action>, level: &Level, chord: KeyChord) -> isize {
    let Some((next, prev)) = step_keys(km, level) else {
        return 0;
    };
    let leader = km.leader();
    let same = |want: KeyChord| match level {
        Level::Top => chord == want,
        Level::Mode(_) => {
            chord.key == want.key
                && (chord.mods == want.mods || chord.mods == want.mods.union(leader))
        }
    };
    if same(next) {
        1
    } else if same(prev) {
        -1
    } else {
        0
    }
}

/// The help key at the right end of every line: `alt+/ keys`, or the
/// command when no chord opens the help.
fn help_hint(km: &Keymap<Action>) -> Hint {
    match help_chord(km) {
        Some(k) => Hint::new(&k.to_string(), "keys"),
        None => Hint::new("", "tatami keys"),
    }
}

/// A topic's keys as entries: each row's keys (arrows folded) and word,
/// and the keys its text names after "also" as an entry of their own
/// (`alt+shift+arrows move`), so the line names every key.
fn entries(keys: &Keys, topic: &str) -> Vec<Hint> {
    let mut out = Vec::new();
    for r in keys.help.topic_rows(topic) {
        let word = keys.word(r);
        out.push(Hint::new(&shown(&r.keys), &word));
        if let Some(also) = r
            .what
            .split_once(" (also ")
            .and_then(|(_, a)| a.strip_suffix(')'))
        {
            out.push(Hint::new(&shown(also), &word));
        }
    }
    out
}

/// A screen's label: the topic with its spaces closed up, and a colon.
fn label(topic: &str) -> String {
    let t: Vec<&str> = topic.split_whitespace().collect();
    format!("{}:", t.join(" "))
}

/// The topics on the line: the modes a chord enters, with that chord
/// (`alt+w workspaces`), the overview's chord, then the headings with
/// keys (`windows`, `layout`, ...), which the step key opens.
fn topics_screen(km: &Keymap<Action>, help: &Help) -> LineScreen {
    let mut entries = Vec::new();
    for m in &crate::modes(km) {
        if let [c] = km.mode_path(m)[..] {
            entries.push(Hint::new(&c.to_string(), m));
        }
    }
    if let Some(k) = overview_chord(km) {
        entries.push(Hint::new(&k.to_string(), "overview"));
    }
    for t in heading_topics() {
        if !help.topic_rows(t).is_empty() {
            entries.push(Hint::new("", t));
        }
    }
    LineScreen {
        label: String::new(),
        entries,
    }
}

/// The line while the leader is held: the topics, then each heading's
/// keys, then each mode's, one page at a time; `alt+] next  alt+/ keys`
/// at the end.
pub fn hold_line(km: &Keymap<Action>, keys: &Keys, step: isize) -> SheetLine {
    let mut screens = vec![topics_screen(km, &keys.help)];
    for t in heading_topics() {
        let e = entries(keys, t);
        if !e.is_empty() {
            screens.push(LineScreen {
                label: label(t),
                entries: e,
            });
        }
    }
    for m in &crate::modes(km) {
        let t = mode_topic(km, m);
        let e = entries(keys, &t);
        if !e.is_empty() {
            screens.push(LineScreen {
                label: label(&t),
                entries: e,
            });
        }
    }
    SheetLine {
        screens,
        step,
        more: step_keys(km, &Level::Top).map(|(n, _)| Hint::new(&n.to_string(), "next")),
        tail: vec![help_hint(km)],
    }
}

/// A mode's line: its keys (`move: h/j/k/l move  H/J/K/L to monitor …`),
/// `Esc back  alt+/ keys` at the end; Tab pages when they do not fit.
pub fn mode_line(km: &Keymap<Action>, keys: &Keys, mode: &str, step: isize) -> SheetLine {
    let t = mode_topic(km, mode);
    SheetLine {
        screens: vec![LineScreen {
            label: format!("{mode}:"),
            entries: entries(keys, &t),
        }],
        step,
        more: step_keys(km, &Level::Mode(mode.to_string()))
            .map(|(n, _)| Hint::new(&n.display_relative(Mods::NONE), "more")),
        tail: vec![Hint::new("Esc", "back"), help_hint(km)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys as help_keys;
    use klug_help::expand_keys;
    use tatami_config::Config;

    const WIDTHS: [usize; 5] = [40, 60, 80, 120, 200];

    fn keymap() -> Keymap<Action> {
        Config::default().keymap().0
    }

    /// The default keymap with `alt+f` rebound, `alt+g` added, a key
    /// added to the move mode and a mode of the user's own.
    fn users_keymap() -> Keymap<Action> {
        let mut km = keymap();
        let bind = |km: &mut Keymap<Action>, mode, k: &str, a: &str| {
            km.bind(
                mode,
                KeyChord::parse(k).unwrap(),
                Action::parse_chain(a).unwrap(),
            )
        };
        bind(&mut km, None, "alt+f", "close");
        bind(&mut km, None, "alt+g", "flatten-workspace-tree");
        bind(&mut km, Some("move"), "x", "swap dfs-prev");
        bind(&mut km, None, "alt+x", "mode extra");
        bind(&mut km, Some("extra"), "y", "balance-sizes");
        bind(&mut km, Some("extra"), "esc", "normal");
        km
    }

    /// Every check the line makes at every width: one line, inside the
    /// width, no entry cut, every entry of every screen on some page.
    fn check(l: &SheetLine, w: usize) -> Vec<LinePage> {
        let all = pages(l, w);
        assert!(!all.is_empty());
        for p in &all {
            let text = p.text();
            assert!(!text.contains('\n'), "{text:?}");
            assert!(width(&text) <= w, "{w}: {} > {w}: {text:?}", width(&text));
            assert!(
                p.line.dropped.is_empty(),
                "{w}: dropped {:?}",
                p.line.dropped
            );
            for &i in &p.line.shown {
                let e = &p.entries[i];
                assert!(text.contains(&e.text()), "{w}: {:?} cut in {text:?}", e);
            }
            // The tail is always there, at the right end.
            let tail = tail_hint(&p.tail).text();
            assert!(text.ends_with(&tail), "{w}: {text:?} ends without {tail:?}");
            assert!(text.ends_with("keys"), "{w}: {text:?}");
        }
        for (si, s) in l.screens.iter().enumerate() {
            for (ei, e) in s.entries.iter().enumerate() {
                assert!(
                    all.iter()
                        .any(|p| p.screen == si && p.line.shown.contains(&ei)),
                    "{w}: {:?} of {:?} on no page",
                    e,
                    s.label
                );
            }
        }
        all
    }

    /// Each key of the keymap is on a page of the line of its level.
    fn covers(all: &[LinePage], key: &str) -> bool {
        all.iter().any(|p| {
            p.line.shown.iter().any(|&i| {
                expand_keys(&p.entries[i].key.replace("arrows", "left/down/up/right"))
                    .iter()
                    .any(|k| k == key)
            })
        })
    }

    #[test]
    fn the_hold_line_is_one_line_at_every_width_and_drops_nothing() {
        for km in [keymap(), users_keymap()] {
            let k = help_keys(&km, "alt");
            let l = hold_line(&km, &k, 0);
            for w in WIDTHS {
                let all = check(&l, w);
                // Every direct chord, and every mode key, is on some page.
                for (mode, chord, _) in km.bindings() {
                    let key = match mode {
                        None => chord.to_string(),
                        Some(_) => crate::mode_key(chord),
                    };
                    assert!(covers(&all, &key), "{w}: {key} ({mode:?}) on no page");
                }
            }
        }
    }

    #[test]
    fn every_mode_line_is_one_line_at_every_width_and_drops_nothing() {
        for km in [keymap(), users_keymap()] {
            let k = help_keys(&km, "alt");
            for m in km.modes() {
                let l = mode_line(&km, &k, m, 0);
                for w in WIDTHS {
                    let all = check(&l, w);
                    for (chord, actions) in km.mode(m).unwrap().iter() {
                        if actions.iter().all(|a| matches!(a, Action::Normal)) {
                            continue;
                        }
                        let key = crate::mode_key(chord);
                        assert!(covers(&all, &key), "{m} at {w}: {key}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_hold_line_opens_on_the_topics_and_steps_through_them() {
        let km = keymap();
        let k = help_keys(&km, "alt");
        let l = hold_line(&km, &k, 0);
        let p = page(&l, 200).unwrap();
        assert_eq!(
            p.text(),
            "alt+m move  alt+r resize  alt+s service  alt+w workspaces  alt+o overview  \
             windows  layout  workspaces  more  modes  alt+] next  alt+/ keys"
        );
        let at = |step: isize, w: usize| page(&SheetLine { step, ..l.clone() }, w).unwrap();
        assert!(
            at(1, 200)
                .text()
                .starts_with("windows:  alt+h/j/k/l focus  ")
        );
        // Back from the topics is the last mode's last page.
        assert!(
            at(-1, 200).text().starts_with("alt+w workspaces:  "),
            "{}",
            at(-1, 200).text()
        );
        // At 80 the topics and the windows keys take pages, each saying
        // where it is, and the step key walks them in order.
        let all = pages(&l, 80);
        assert!(all[0].text().contains("... 1/"), "{}", all[0].text());
        let first = all.iter().position(|p| p.screen == 1).unwrap();
        let p = at(first as isize, 80);
        assert_eq!(p, all[first]);
        assert!(p.text().starts_with("windows:  "), "{}", p.text());
        assert!(p.text().contains("... 1/"), "{}", p.text());
        assert!(p.text().ends_with("alt+] next  alt+/ keys"));
        assert_eq!(at(all.len() as isize, 80), all[0], "wraps");
    }

    #[test]
    fn a_mode_line_reads_like_the_mode() {
        let km = keymap();
        let k = help_keys(&km, "alt");
        let l = mode_line(&km, &k, "move", 0);
        assert_eq!(
            page(&l, 200).unwrap().text(),
            "move:  h/j/k/l move  H/J/K/L to monitor  n swap next  Esc back  alt+/ keys"
        );
        // Narrow: Tab pages it, and says so.
        let p = page(&l, 60).unwrap();
        assert!(p.text().contains("... 1/"), "{}", p.text());
        assert!(
            p.text().ends_with("tab more  Esc back  alt+/ keys"),
            "{}",
            p.text()
        );
    }

    #[test]
    fn step_keys_are_never_bound_keys() {
        let km = keymap();
        let (n, p) = step_keys(&km, &Level::Top).unwrap();
        assert_eq!(
            (n.to_string(), p.to_string()),
            ("alt+]".into(), "alt+[".into())
        );
        // The user binds alt+]: the next free pair steps instead.
        let mut km2 = keymap();
        km2.bind(
            None,
            KeyChord::parse("alt+]").unwrap(),
            Action::parse_chain("close").unwrap(),
        );
        let (n, _) = step_keys(&km2, &Level::Top).unwrap();
        assert_eq!(n.to_string(), "alt+.");
        assert_eq!(
            step_of(&km2, &Level::Top, KeyChord::parse("alt+]").unwrap()),
            0
        );
        assert_eq!(
            step_of(&km2, &Level::Top, KeyChord::parse("alt+,").unwrap()),
            -1
        );
        // Modes: Tab, with or without alt still held.
        let move_ = Level::Mode("move".into());
        assert_eq!(step_of(&km, &move_, KeyChord::parse("tab").unwrap()), 1);
        assert_eq!(step_of(&km, &move_, KeyChord::parse("alt+tab").unwrap()), 1);
        assert_eq!(
            step_of(&km, &move_, KeyChord::parse("shift+tab").unwrap()),
            -1
        );
        assert_eq!(step_of(&km, &move_, KeyChord::parse("h").unwrap()), 0);
        // No bound key of any level steps.
        for (mode, chord, _) in km.bindings() {
            let level = mode.map_or(Level::Top, |m| Level::Mode(m.to_string()));
            assert_eq!(step_of(&km, &level, *chord), 0, "{chord} in {mode:?}");
        }
    }
}
