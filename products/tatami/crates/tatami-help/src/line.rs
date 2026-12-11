//! The one-line sheets: holding the leader, and a mode's sheet. Level 0
//! of the drill-down: one line that never wraps and never drops a key.
//!
//! A [`SheetLine`] is a list of screens (a topic's label and its
//! entries), a step (which page of which screen is up) and the tail
//! (`alt+] next  alt+/ keys`). [`pages`] lays every screen out at a
//! width with [`klug_help::one_line`]: what does not fit one line goes
//! to the next page (`... 1/3`), never cut. The step key walks the pages
//! of all the screens in order, wrapping, so holding `alt` and pressing
//! `alt+]` goes from the first screen (the mode chords, the overview and
//! the everyday keys) to the windows keys, page by page, then layout,
//! and on through every mode's keys.
//!
//! Every entry on a line is a key that can be pressed, with its word: a
//! word with no key is "just text", with nothing to do with it. The only
//! words without a key are a screen's `label:`, in front of the keys it
//! names, and the tail (`tatami keys` when no chord opens the help).
//! Arrows that repeat what `h/j/k/l` do are left to the full help
//! ([`crate::Keys::also_on_line`]).
//!
//! The width is the backend's (`sheet::compose` is given it), so the
//! reactor keeps only a step count, and the pages are worked out where
//! the line is drawn.

use klug_help::{Hint, HintLine, SEP, one_line};
use tatami_keymap::{KeyChord, KeyName, Keymap, Level, Mods};
use tatami_protocol::Action;

use crate::{Keys, heading_topics, help_chord, mode_topic, overview_chord, shown};

/// One topic on the line: its label (`windows:`; empty for the first
/// screen) and its entries.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LineScreen {
    pub label: String,
    /// Each on some page, whatever the width.
    pub entries: Vec<Hint>,
    /// Shown, in order, in what the last page leaves beside the entries,
    /// as many whole ones as fit; never a page of their own (the first
    /// screen's everyday keys).
    pub fill: Vec<Hint>,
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
        // The fill goes on the last page while it fits there: the same
        // pages, the new entry on the last.
        let last = first.pages - 1;
        for f in &s.fill {
            let mut more = entries.clone();
            more.push(f.clone());
            let l = one_line(&more, room, Some(&th), last);
            if l.pages != first.pages || !l.shown.contains(&(more.len() - 1)) {
                break;
            }
            entries = more;
        }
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
/// (`alt+arrows resize`), unless they are arrows that repeat its letters
/// ([`Keys::also_on_line`]). A key the tail already shows (`alt+/ keys`)
/// is left to the tail.
fn entries(keys: &Keys, topic: &str, tail: &[Hint]) -> Vec<Hint> {
    let mut out = Vec::new();
    for r in keys.help.topic_rows(topic) {
        let word = keys.word(r);
        out.push(Hint::new(&shown(&r.keys), &word));
        if keys.also_on_line(r)
            && let Some(also) = r
                .what
                .split_once(" (also ")
                .and_then(|(_, a)| a.strip_suffix(')'))
        {
            out.push(Hint::new(&shown(also), &word));
        }
    }
    out.retain(|e| !tail.iter().any(|t| !t.key.is_empty() && t.key == e.key));
    out
}

/// A screen's label: the topic with its spaces closed up, and a colon.
fn label(topic: &str) -> String {
    let t: Vec<&str> = topic.split_whitespace().collect();
    format!("{}:", t.join(" "))
}

/// The first screen: the modes a chord enters, with that chord (`alt+m
/// move`), the overview's chord, then in what room is left the everyday
/// keys, from the headings in order (`alt+h/j/k/l focus`, ...). Each a key
/// to press; the headings themselves are the labels of the screens the
/// step key opens.
fn first_screen(km: &Keymap<Action>, keys: &Keys, tail: &[Hint]) -> LineScreen {
    let mut chords = Vec::new();
    for m in &crate::modes(km) {
        if let [c] = km.mode_path(m)[..] {
            chords.push(Hint::new(&c.to_string(), m));
        }
    }
    if let Some(k) = overview_chord(km) {
        chords.push(Hint::new(&k.to_string(), "overview"));
    }
    let mut fill: Vec<Hint> = Vec::new();
    for t in heading_topics() {
        // The mode chords are there already.
        if t == crate::topic::MODES {
            continue;
        }
        for e in entries(keys, t, tail) {
            if !chords.iter().chain(&fill).any(|x| x.key == e.key) {
                fill.push(e);
            }
        }
    }
    LineScreen {
        label: String::new(),
        entries: chords,
        fill,
    }
}

/// The line while the leader is held: the first screen, then each
/// heading's keys, then each mode's, one page at a time; `alt+] next
/// alt+/ keys` at the end.
pub fn hold_line(km: &Keymap<Action>, keys: &Keys, step: isize) -> SheetLine {
    let tail = vec![help_hint(km)];
    let mut screens = vec![first_screen(km, keys, &tail)];
    let topics = heading_topics()
        .into_iter()
        .map(str::to_string)
        .chain(crate::modes(km).into_iter().map(|m| mode_topic(km, &m)));
    for t in topics {
        let e = entries(keys, &t, &tail);
        if !e.is_empty() {
            screens.push(LineScreen {
                label: label(&t),
                entries: e,
                fill: Vec::new(),
            });
        }
    }
    SheetLine {
        screens,
        step,
        more: step_keys(km, &Level::Top).map(|(n, _)| Hint::new(&n.to_string(), "next")),
        tail,
    }
}

/// A mode's line: its keys (`move: h/j/k/l move  H/J/K/L to monitor …`),
/// `Esc back  alt+/ keys` at the end; Tab pages when they do not fit.
pub fn mode_line(km: &Keymap<Action>, keys: &Keys, mode: &str, step: isize) -> SheetLine {
    let t = mode_topic(km, mode);
    let tail = vec![Hint::new("Esc", "back"), help_hint(km)];
    SheetLine {
        screens: vec![LineScreen {
            label: format!("{mode}:"),
            entries: entries(keys, &t, &tail),
            fill: Vec::new(),
        }],
        step,
        more: step_keys(km, &Level::Mode(mode.to_string()))
            .map(|(n, _)| Hint::new(&n.display_relative(Mods::NONE), "more")),
        tail,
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
        bind(&mut km, Some("move"), "left", "move left");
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

    fn expand(keys: &str) -> Vec<String> {
        expand_keys(&keys.replace("arrows", "left/down/up/right"))
    }

    /// Each key of the keymap is on a page of the line of its level, or
    /// in its tail.
    fn covers(all: &[LinePage], key: &str) -> bool {
        all.iter().any(|p| {
            p.line
                .shown
                .iter()
                .map(|&i| &p.entries[i])
                .chain(&p.tail)
                .any(|e| expand(&e.key).iter().any(|k| k == key))
        })
    }

    /// (topic, key) for the arrows the line leaves to the full help:
    /// those beside letters that do the same ([`Keys::also_on_line`]).
    fn quiet(k: &Keys) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for r in k.help.rows() {
            if k.also_on_line(r) {
                continue;
            }
            let also = r.what.split_once(" (also ").unwrap().1;
            for key in expand(also.strip_suffix(')').unwrap()) {
                out.push((klug_help::topic_of(r).to_string(), key));
            }
        }
        out
    }

    #[test]
    fn the_hold_line_is_one_line_at_every_width_and_drops_nothing() {
        for km in [keymap(), users_keymap()] {
            let k = help_keys(&km, "alt");
            let l = hold_line(&km, &k, 0);
            let quiet = quiet(&k);
            for w in WIDTHS {
                let all = check(&l, w);
                // Every direct chord, and every mode key, is on some page,
                // but for the arrows that repeat the letters.
                for (mode, chord, actions) in km.bindings() {
                    let (key, quiet) = match mode {
                        None => (
                            chord.to_string(),
                            quiet.iter().any(|(t, q)| {
                                heading_topics().contains(&t.as_str()) && *q == chord.to_string()
                            }),
                        ),
                        Some(m) => {
                            let key = crate::mode_key(chord);
                            let t = mode_topic(&km, m);
                            let q = quiet.contains(&(t, key.clone()));
                            (key, q)
                        }
                    };
                    // A mode key on its mode's screen (`left` is on
                    // another mode's too); Esc and Enter on `modes:`.
                    let leaves = actions.iter().all(|a| matches!(a, Action::Normal));
                    let screen = mode.filter(|_| !leaves).map(|m| {
                        let t = label(&mode_topic(&km, m));
                        l.screens.iter().position(|s| s.label == t).unwrap()
                    });
                    let on: Vec<LinePage> = all
                        .iter()
                        .filter(|p| screen.is_none_or(|s| s == p.screen))
                        .cloned()
                        .collect();
                    assert_eq!(
                        covers(&on, &key),
                        !quiet,
                        "{w}: {key} ({mode:?}) on a page: quiet {quiet}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_mode_line_is_one_line_at_every_width_and_drops_nothing() {
        for km in [keymap(), users_keymap()] {
            let k = help_keys(&km, "alt");
            let quiet = quiet(&k);
            for m in km.modes() {
                let l = mode_line(&km, &k, m, 0);
                let t = mode_topic(&km, m);
                for w in WIDTHS {
                    let all = check(&l, w);
                    for (chord, actions) in km.mode(m).unwrap().iter() {
                        if actions.iter().all(|a| matches!(a, Action::Normal)) {
                            continue;
                        }
                        let key = crate::mode_key(chord);
                        let q = quiet.contains(&(t.clone(), key.clone()));
                        assert_eq!(covers(&all, &key), !q, "{m} at {w}: {key}");
                    }
                }
            }
        }
    }

    /// The vim user's arrows: `alt+shift+arrows` move as `alt+shift+h/j/k/l`
    /// do, so the line shows the letters; the full help keeps both.
    #[test]
    fn arrows_that_repeat_the_letters_are_left_to_the_full_help() {
        for km in [keymap(), users_keymap()] {
            let k = help_keys(&km, "alt");
            let q = quiet(&k);
            assert!(
                q.contains(&("windows".into(), "alt+shift+left".into())),
                "{q:?}"
            );
            let l = hold_line(&km, &k, 0);
            for p in pages(&l, 200) {
                assert!(!p.text().contains("alt+shift+arrows"), "{}", p.text());
            }
            // Still in the help, and alt+arrows (resize, no letters
            // beside them) still on the line.
            assert!(
                k.help
                    .rows()
                    .iter()
                    .any(|r| r.what.contains("alt+shift+left"))
            );
            assert!(
                pages(&l, 200)
                    .iter()
                    .any(|p| p.text().contains("alt+arrows resize"))
            );
        }
        // In a mode too: the user's `left` beside move's `h`.
        let km = users_keymap();
        let k = help_keys(&km, "alt");
        let move_ = mode_topic(&km, "move");
        assert!(quiet(&k).contains(&(move_, "left".into())));
        let p = page(&mode_line(&km, &k, "move", 0), 200).unwrap();
        assert!(
            p.text().starts_with("move:  h/j/k/l move  "),
            "{}",
            p.text()
        );
        assert!(!p.text().contains("left"), "{}", p.text());
    }

    /// A word with no key is text with nothing to do with it: every entry
    /// on every line names a key, but for a screen's label and the tail,
    /// which is shown once.
    #[test]
    fn every_entry_on_a_line_is_a_key_to_press() {
        for km in [keymap(), users_keymap()] {
            let k = help_keys(&km, "alt");
            let mut lines = vec![("hold".to_string(), hold_line(&km, &k, 0))];
            for m in km.modes() {
                lines.push((m.clone(), mode_line(&km, &k, m, 0)));
            }
            for (name, l) in &lines {
                for w in [60, 80, 120, 200] {
                    let all = pages(l, w);
                    assert!(!all.is_empty());
                    for p in &all {
                        let text = p.text();
                        assert!(width(&text) <= w, "{name} {w}: {text}");
                        assert!(p.label.is_empty() || p.label.ends_with(':'), "{text}");
                        assert!(p.line.dropped.is_empty(), "{name} {w}: {text}");
                        for &i in &p.line.shown {
                            let e = &p.entries[i];
                            assert!(!e.key.is_empty(), "{name} {w}: {e:?} in {text}");
                        }
                        for t in &p.tail {
                            assert!(!t.key.is_empty(), "{name} {w}: {t:?}");
                            assert_eq!(text.matches(&t.text()).count(), 1, "{name} {w}: {text}");
                        }
                        // The tail is the step key (when paged) and the
                        // tail entries, at the end, and nothing else.
                        let tail = tail_hint(&p.tail).text();
                        assert!(text.ends_with(&tail), "{name} {w}: {text}");
                        assert_eq!(text.matches("alt+/ keys").count(), 1, "{name} {w}: {text}");
                    }
                }
            }
        }
        // The overview's and the chooser's hints, too.
        for searching in [false, true] {
            for shown in [false, true] {
                for (key, word) in crate::tables::overview_hint(searching, shown) {
                    assert!(!key.is_empty(), "overview: {word}");
                }
            }
        }
        for (key, word) in crate::tables::chooser_hint() {
            assert!(!key.is_empty(), "chooser: {word}");
        }
    }

    #[test]
    fn the_hold_line_opens_on_keys_and_steps_through_the_topics() {
        let km = keymap();
        let k = help_keys(&km, "alt");
        let l = hold_line(&km, &k, 0);
        let p = page(&l, 200).unwrap();
        assert_eq!(
            p.text(),
            "alt+m move  alt+r resize  alt+s service  alt+w workspaces  alt+o overview  \
             alt+h/j/k/l focus  alt+shift+h/j/k/l move  alt+arrows resize  \
             alt+n/p next/previous  alt+f fullscreen  alt+] next  alt+/ keys"
        );
        let at = |step: isize, w: usize| page(&SheetLine { step, ..l.clone() }, w).unwrap();
        assert!(
            at(1, 200)
                .text()
                .starts_with("windows:  alt+h/j/k/l focus  ")
        );
        // The first screen is the mode chords and the everyday keys at
        // every width, as many as fit, never a bare word.
        for w in WIDTHS {
            let first: Vec<LinePage> = pages(&l, w).into_iter().filter(|p| p.screen == 0).collect();
            assert!(first[0].text().starts_with("alt+m move"), "{w}");
            let last = first.last().unwrap();
            assert!(
                last.line
                    .shown
                    .iter()
                    .all(|&i| !last.entries[i].key.is_empty()),
                "{w}"
            );
        }
        // Back from the first screen is the last mode's last page.
        assert!(
            at(-1, 200).text().starts_with("alt+w workspaces:  "),
            "{}",
            at(-1, 200).text()
        );
        // At 80 the first screen and the windows keys take pages, each saying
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
