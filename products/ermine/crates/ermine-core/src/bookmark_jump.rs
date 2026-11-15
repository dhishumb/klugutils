//! `:bookmark-jump`: a picker that opens a bookmark by its label, without a list page and
//! hints. A place (the top level, a folder, or the quickmarks) lists its folders first,
//! then its bookmarks, each with a label: the bookmark's own key (`:bookmark-key`,
//! `key` in `bookmarks.toml`) or one generated from `hints.chars` by the hint label
//! generator, in list order, avoiding the chosen keys and their prefixes. Typing a label
//! opens the bookmark at once (Shift, or `-t`, in a new tab) or shows the folder;
//! Backspace goes up. Anything that is not a label starts a filter over the place and
//! everything below it (`/` starts one explicitly); the matches are numbered and a
//! number picks one, as a choice prompt does. Pure state: the shell draws the rows and
//! opens what [`Step::Open`] names.

use crate::hints::{self, HintSettings};
use crate::urlmarks::{self, Bookmark, Bookmarks, Quickmarks, keys_clash};
use std::collections::HashMap;

/// What a row stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// The quickmarks, listed like a folder at the top level.
    Quickmarks,
    Bookmark,
    Quickmark,
}

/// One row of the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    /// What to type; empty when no label could be generated (the filter still finds it).
    pub label: String,
    /// The label is the bookmark's own key.
    pub chosen: bool,
    /// The bookmark's title (its URL when it has none), the folder's name.
    pub title: String,
    /// The host of a bookmark, the count of a folder.
    pub detail: String,
    /// A bookmark's or quickmark's URL, a folder's path.
    pub target: String,
}

/// Where the picker is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A folder path, `""` for the top level.
    Folder(String),
    Quickmarks,
}

/// What a key did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The picker changed (or not); it stays open.
    Stay,
    /// Open this URL, in a new tab when `tab`; the picker is done.
    Open { url: String, tab: bool },
    /// Say this; the picker stays open.
    Error(String),
}

/// How many labels the generator may be asked for before it gives up on the rows that
/// are left (only when the chosen keys take nearly every character).
const MAX_CANDIDATES: usize = 20_000;

/// Labels for rows whose own keys are `keys` (`""` where a row has none): the chosen
/// keys as they are, the others from [`hints::hint_strings`] in order, leaving out every
/// label that clashes with a chosen key ([`keys_clash`]). The chosen keys must not clash
/// with each other (`Bookmarks::set_key` refuses that). A row gets `""` only when the
/// chosen keys leave no room (every character of `hints.chars` taken).
pub fn labels(keys: &[&str], settings: &HintSettings) -> Vec<String> {
    let chosen: Vec<&str> = keys.iter().copied().filter(|k| !k.is_empty()).collect();
    let need = keys.len() - chosen.len();
    let mut generated = Vec::new();
    if need > 0 {
        let mut count = need;
        let mut tries = 0;
        loop {
            let free: Vec<String> = hints::hint_strings(count, settings)
                .into_iter()
                .filter(|l| !chosen.iter().any(|c| keys_clash(c, l)))
                .collect();
            if free.len() >= need || count >= MAX_CANDIDATES {
                generated = free;
                generated.truncate(need);
                break;
            }
            // One more label per missing one keeps them as short as they can be; when that
            // converges slowly (most characters taken), double.
            tries += 1;
            count = if tries < 32 {
                count + (need - free.len())
            } else {
                count * 2
            }
            .min(MAX_CANDIDATES);
        }
    }
    let mut generated = generated.into_iter();
    keys.iter()
        .map(|k| {
            if k.is_empty() {
                generated.next().unwrap_or_default()
            } else {
                k.to_string()
            }
        })
        .collect()
}

/// The host of a URL without `www.` (`https://www.example.com/x` -> `example.com`); the
/// URL itself when it has none.
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() { url } else { host }
}

fn count_text(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn title_or_url(title: &str, url: &str) -> String {
    if title.trim().is_empty() {
        url.to_string()
    } else {
        title.trim().to_string()
    }
}

/// The rows of `place` with their labels: subfolders, the quickmarks (at the top level,
/// when there are any), then the bookmarks directly in it. Also what `ermine://bookmarks`
/// shows in its Key column.
pub fn place_rows(
    bookmarks: &Bookmarks,
    quickmarks: &[(String, String)],
    place: &Place,
    settings: &HintSettings,
) -> Vec<Row> {
    let row = |kind, key: &str, title: String, detail: String, target: String| Row {
        kind,
        label: key.to_string(),
        chosen: !key.is_empty(),
        title,
        detail,
        target,
    };
    let mut rows = Vec::new();
    match place {
        Place::Quickmarks => {
            for (name, url) in quickmarks {
                let detail = host_of(url).to_string();
                rows.push(row(Kind::Quickmark, "", name.clone(), detail, url.clone()));
            }
        }
        Place::Folder(folder) => {
            for f in bookmarks.subfolders(folder) {
                let name = f.rsplit('/').next().unwrap_or(f).to_string();
                let detail = count_text(bookmarks.count_in(f), "bookmark", "bookmarks");
                rows.push(row(Kind::Folder, "", name, detail, f.clone()));
            }
            if folder.is_empty() && !quickmarks.is_empty() {
                let detail = count_text(quickmarks.len(), "quickmark", "quickmarks");
                rows.push(row(
                    Kind::Quickmarks,
                    "",
                    "Quickmarks".into(),
                    detail,
                    String::new(),
                ));
            }
            for b in bookmarks.iter().filter(|b| &b.folder == folder) {
                rows.push(row(
                    Kind::Bookmark,
                    &b.key,
                    title_or_url(&b.title, &b.url),
                    host_of(&b.url).to_string(),
                    b.url.clone(),
                ));
            }
        }
    }
    let keys: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    let labels = labels(&keys, settings);
    for (r, l) in rows.iter_mut().zip(labels) {
        r.label = l;
    }
    rows
}

/// What to type in the picker for every bookmark, folder and quickmark: the label of
/// each level from the top down (`["a", "j"]`: the folder labelled `a`, then `j` in it).
/// Missing where a level has no label. Computed for all of them at once, in time linear
/// in the number of bookmarks and folders (`ermine://bookmarks` shows them).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyPaths {
    pub bookmarks: HashMap<String, Vec<String>>,
    pub folders: HashMap<String, Vec<String>>,
    /// In quickmark file order.
    pub quickmarks: Vec<Option<Vec<String>>>,
}

/// [`KeyPaths`] for `bookmarks` and `quickmarks` quickmarks, labelled as [`place_rows`]
/// labels each place.
pub fn key_paths(bookmarks: &Bookmarks, quickmarks: usize, settings: &HintSettings) -> KeyPaths {
    let mut marks_in: HashMap<&str, Vec<&Bookmark>> = HashMap::new();
    for b in bookmarks.iter() {
        marks_in.entry(b.folder.as_str()).or_default().push(b);
    }
    let mut subs: HashMap<&str, Vec<&str>> = HashMap::new();
    for f in bookmarks.folders() {
        subs.entry(urlmarks::parent_folder(f)).or_default().push(f);
    }
    let mut out = KeyPaths {
        quickmarks: vec![None; quickmarks],
        ..KeyPaths::default()
    };
    let path = |prefix: &[String], label: &str| {
        (!label.is_empty()).then(|| {
            let mut p = prefix.to_vec();
            p.push(label.to_string());
            p
        })
    };
    let mut todo: Vec<(&str, Vec<String>)> = vec![("", Vec::new())];
    while let Some((folder, prefix)) = todo.pop() {
        let sub = subs.get(folder).map_or(&[][..], |v| v.as_slice());
        let marks = marks_in.get(folder).map_or(&[][..], |v| v.as_slice());
        let quick = folder.is_empty() && quickmarks > 0;
        let mut keys = vec![""; sub.len() + usize::from(quick)];
        keys.extend(marks.iter().map(|m| m.key.as_str()));
        let labels = labels(&keys, settings);
        for (f, label) in sub.iter().zip(&labels) {
            if let Some(p) = path(&prefix, label) {
                out.folders.insert(f.to_string(), p.clone());
                todo.push((f, p));
            }
        }
        if quick && let Some(p) = path(&prefix, &labels[sub.len()]) {
            let own = self::labels(&vec![""; quickmarks], settings);
            out.quickmarks = own.iter().map(|l| path(&p, l)).collect();
        }
        let first = sub.len() + usize::from(quick);
        for (m, label) in marks.iter().zip(&labels[first..]) {
            if let Some(p) = path(&prefix, label) {
                out.bookmarks.insert(m.url.clone(), p);
            }
        }
    }
    out
}

/// The quickmarks as `(name, url)` pairs, as [`place_rows`] takes them.
pub fn quickmark_pairs(q: &Quickmarks) -> Vec<(String, String)> {
    q.iter()
        .map(|(n, u)| (n.to_string(), u.to_string()))
        .collect()
}

/// The picker's state; see the module documentation.
#[derive(Clone, Debug)]
pub struct Picker {
    bookmarks: Bookmarks,
    quickmarks: Vec<(String, String)>,
    settings: HintSettings,
    /// `-t`: every pick opens in a new tab.
    tab: bool,
    place: Place,
    /// The label typed so far (browsing), or the digits of a match (filtering).
    typed: String,
    /// Shift was held for a character of the typed label.
    shift: bool,
    /// The filter text while filtering.
    filter: Option<String>,
    /// The filter was started with `/` (so it stays on when emptied).
    slash: bool,
    rows: Vec<Row>,
    /// Index into [`Picker::visible`].
    selected: usize,
}

impl Picker {
    pub fn new(
        bookmarks: Bookmarks,
        quickmarks: Vec<(String, String)>,
        settings: HintSettings,
        tab: bool,
    ) -> Self {
        let mut p = Self {
            bookmarks,
            quickmarks,
            settings,
            tab,
            place: Place::Folder(String::new()),
            typed: String::new(),
            shift: false,
            filter: None,
            slash: false,
            rows: Vec::new(),
            selected: 0,
        };
        p.rebuild();
        p
    }

    /// Nothing to pick: no bookmarks, folders or quickmarks.
    pub fn is_empty(&self) -> bool {
        self.bookmarks.is_empty()
            && self.bookmarks.folders().is_empty()
            && self.quickmarks.is_empty()
    }

    pub fn place(&self) -> &Place {
        &self.place
    }

    pub fn filter(&self) -> Option<&str> {
        self.filter.as_deref()
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// The prompt's title: `Bookmarks`, `Bookmarks › Work/Jira` or `Quickmarks`.
    pub fn title(&self) -> String {
        match &self.place {
            Place::Quickmarks => "Quickmarks".into(),
            Place::Folder(f) if f.is_empty() => "Bookmarks".into(),
            Place::Folder(f) => format!("Bookmarks \u{203a} {f}"),
        }
    }

    /// What was typed, as the statusbar shows it: the label so far, or `/filter` and the
    /// digits of a match.
    pub fn input_text(&self) -> String {
        match &self.filter {
            None => self.typed.clone(),
            Some(f) if self.typed.is_empty() => format!("/{f}"),
            Some(f) => format!("/{f} {}", self.typed),
        }
    }

    /// The rows the typed label still matches (all of them while nothing is typed).
    pub fn visible(&self) -> Vec<&Row> {
        self.rows
            .iter()
            .filter(|r| {
                self.typed.is_empty() || (!r.label.is_empty() && r.label.starts_with(&self.typed))
            })
            .collect()
    }

    /// Index of the selected row in [`Picker::visible`].
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Recompute the rows for the place, or the matches for the filter.
    fn rebuild(&mut self) {
        self.typed.clear();
        self.shift = false;
        self.selected = 0;
        self.rows = match &self.filter {
            None => place_rows(
                &self.bookmarks,
                &self.quickmarks,
                &self.place,
                &self.settings,
            ),
            Some(f) => self.matches(f),
        };
    }

    /// The filter's matches below the place, numbered: folders, bookmarks (with their
    /// folder), then quickmarks (at the top level and in the quickmarks).
    fn matches(&self, filter: &str) -> Vec<Row> {
        let words = Some(filter).filter(|f| !f.trim().is_empty());
        let mut rows = Vec::new();
        let (folder, quick) = match &self.place {
            Place::Folder(f) => (Some(f.as_str()), f.is_empty()),
            Place::Quickmarks => (None, true),
        };
        if let Some(folder) = folder {
            let below = |path: &str| {
                folder.is_empty()
                    || path == folder
                    || path
                        .strip_prefix(folder)
                        .is_some_and(|r| r.starts_with('/'))
            };
            for f in self.bookmarks.folders() {
                if f != folder && below(f) && hints::filter_matches(words, f) {
                    rows.push(Row {
                        kind: Kind::Folder,
                        label: String::new(),
                        chosen: false,
                        title: f.clone(),
                        detail: count_text(self.bookmarks.count_in(f), "bookmark", "bookmarks"),
                        target: f.clone(),
                    });
                }
            }
            for b in self.bookmarks.iter().filter(|b| below(&b.folder)) {
                let text = format!("{} {} {}", b.title, b.url, b.folder);
                if hints::filter_matches(words, &text) {
                    rows.push(Row {
                        kind: Kind::Bookmark,
                        label: String::new(),
                        chosen: false,
                        title: title_or_url(&b.label(), &b.url),
                        detail: host_of(&b.url).to_string(),
                        target: b.url.clone(),
                    });
                }
            }
        }
        if quick {
            for (name, url) in &self.quickmarks {
                if hints::filter_matches(words, &format!("{name} {url}")) {
                    rows.push(Row {
                        kind: Kind::Quickmark,
                        label: String::new(),
                        chosen: false,
                        title: name.clone(),
                        detail: host_of(url).to_string(),
                        target: url.clone(),
                    });
                }
            }
        }
        for (i, r) in rows.iter_mut().enumerate() {
            r.label = (i + 1).to_string();
        }
        rows
    }

    /// Pick `row`: a folder is shown, a bookmark opened.
    fn fire(&mut self, row: Row, shift: bool) -> Step {
        match row.kind {
            Kind::Folder | Kind::Quickmarks => {
                self.place = if row.kind == Kind::Folder {
                    Place::Folder(row.target)
                } else {
                    Place::Quickmarks
                };
                self.filter = None;
                self.slash = false;
                self.rebuild();
                Step::Stay
            }
            Kind::Bookmark | Kind::Quickmark => Step::Open {
                url: row.target,
                tab: self.tab || shift,
            },
        }
    }

    fn start_filter(&mut self, text: String, slash: bool) {
        self.filter = Some(text);
        self.slash = slash;
        self.rebuild();
    }

    /// A typed character (Shift shows as a capital).
    pub fn type_char(&mut self, c: char) -> Step {
        if self.filter.is_some() {
            return self.type_filter(c);
        }
        if c == '/' && self.typed.is_empty() {
            self.start_filter(String::new(), true);
            return Step::Stay;
        }
        let shift = c.is_uppercase();
        let mut candidate = self.typed.clone();
        candidate.extend(c.to_lowercase());
        if let Some(row) = self.rows.iter().find(|r| r.label == candidate).cloned() {
            let shift = shift || self.shift;
            return self.fire(row, shift);
        }
        if self.rows.iter().any(|r| r.label.starts_with(&candidate)) {
            self.typed = candidate;
            self.shift |= shift;
            self.selected = 0;
            return Step::Stay;
        }
        // Not a label: the start of a filter (`jira` where `j` begins labels but `ji`
        // none), in the case it was typed.
        let mut text = self.typed.clone();
        text.push(c);
        self.start_filter(text, false);
        Step::Stay
    }

    /// A character while filtering: digits pick a match (as soon as they name exactly
    /// one: `3` of up to 9, `12` of up to 99), anything else narrows the filter.
    fn type_filter(&mut self, c: char) -> Step {
        if c.is_ascii_digit() && !self.rows.is_empty() {
            self.typed.push(c);
            self.selected = 0;
            let len = self.rows.len();
            return match self.typed.parse::<usize>() {
                Ok(n) if (1..=len).contains(&n) && n * 10 > len => {
                    let row = self.rows[n - 1].clone();
                    self.fire(row, false)
                }
                Ok(n) if (1..=len).contains(&n) => Step::Stay,
                _ => {
                    let typed = std::mem::take(&mut self.typed);
                    Step::Error(format!("No match {typed}"))
                }
            };
        }
        if let Some(f) = &mut self.filter {
            f.push(c);
        }
        self.rebuild();
        Step::Stay
    }

    /// Backspace: the last typed character, else the filter's, else up one level.
    pub fn backspace(&mut self) -> Step {
        if self.typed.pop().is_some() {
            self.selected = 0;
            if self.typed.is_empty() {
                self.shift = false;
            }
            return Step::Stay;
        }
        if let Some(f) = &mut self.filter {
            if f.pop().is_none() || (f.is_empty() && !self.slash) {
                self.filter = None;
                self.slash = false;
            }
            self.rebuild();
            return Step::Stay;
        }
        let up = match &self.place {
            Place::Quickmarks => Some(Place::Folder(String::new())),
            Place::Folder(f) if !f.is_empty() => {
                Some(Place::Folder(urlmarks::parent_folder(f).to_string()))
            }
            Place::Folder(_) => None,
        };
        if let Some(up) = up {
            self.place = up;
            self.rebuild();
        }
        Step::Stay
    }

    /// Return: the match the typed digits name, else the selected row. With `shift`, a
    /// bookmark opens in a new tab.
    pub fn accept(&mut self, shift: bool) -> Step {
        if self.filter.is_some() && !self.typed.is_empty() {
            let n = self.typed.parse::<usize>().unwrap_or(0);
            if (1..=self.rows.len()).contains(&n) {
                let row = self.rows[n - 1].clone();
                return self.fire(row, shift);
            }
        }
        let row = self.visible().get(self.selected).map(|r| (*r).clone());
        match row {
            Some(row) => {
                let shift = shift || self.shift;
                self.fire(row, shift)
            }
            None if self.filter.is_some() => Step::Error("No match".into()),
            None => Step::Error("Nothing here".into()),
        }
    }

    /// Tab / Down (`next`), Shift-Tab / Up: move the selection, wrapping.
    pub fn focus(&mut self, next: bool) {
        let n = self.visible().len();
        if n == 0 {
            return;
        }
        self.selected = if next {
            (self.selected + 1) % n
        } else {
            (self.selected + n - 1) % n
        };
    }

    /// `prompt-accept TEXT`: TEXT typed character by character, until one opens a
    /// bookmark or fails.
    pub fn answer(&mut self, text: &str) -> Step {
        for c in text.chars() {
            match self.type_char(c) {
                Step::Stay => {}
                done => return done,
            }
        }
        Step::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hints::HintMode;

    const NOW: &str = "2026-11-04T09:00:00Z";

    fn settings() -> HintSettings {
        HintSettings::default() // asdfghjkl, scattered, min 1
    }

    fn marks() -> Bookmarks {
        let mut b = Bookmarks::default();
        b.add("https://jira.example/", "Jira", "Work", NOW, false)
            .unwrap();
        b.add("https://wiki.example/", "Wiki", "Work/Docs", NOW, false)
            .unwrap();
        b.add("https://www.alpha.example/a", "Alpha", "", NOW, false)
            .unwrap();
        b.add("https://beta.example/", "", "", NOW, false).unwrap();
        b.create_folder("Play").unwrap();
        b
    }

    fn quick() -> Vec<(String, String)> {
        vec![("gh".into(), "https://github.com/".into())]
    }

    fn picker(b: Bookmarks, tab: bool) -> Picker {
        Picker::new(b, quick(), settings(), tab)
    }

    fn labels_of(p: &Picker) -> Vec<(String, String)> {
        p.visible()
            .iter()
            .map(|r| (r.label.clone(), r.title.clone()))
            .collect()
    }

    fn open(url: &str, tab: bool) -> Step {
        Step::Open {
            url: url.into(),
            tab,
        }
    }

    #[test]
    fn generated_labels_follow_list_order_folders_first() {
        let p = picker(marks(), false);
        assert_eq!(
            labels_of(&p),
            [
                ("a", "Work"),
                ("s", "Play"),
                ("d", "Quickmarks"),
                ("f", "Alpha"),
                ("g", "https://beta.example/"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        let rows = p.visible();
        assert_eq!(rows[0].detail, "2 bookmarks");
        assert_eq!(rows[2].detail, "1 quickmark");
        assert_eq!(rows[3].detail, "alpha.example");
        assert_eq!(p.title(), "Bookmarks");
    }

    #[test]
    fn chosen_keys_are_kept_and_generated_ones_avoid_them_and_their_prefixes() {
        let s = settings();
        // `a` is taken; `sd` makes every label starting with `s` unusable (the
        // generator's `s` is its prefix); the rest are generated in order.
        assert_eq!(
            labels(&["", "a", "", "sd", ""], &s),
            ["d", "a", "f", "sd", "g"]
        );
        // Deterministic.
        assert_eq!(
            labels(&["", "a", "", "sd", ""], &s),
            labels(&["", "a", "", "sd", ""], &s)
        );
        // Many rows: two-character labels, none clashing with the chosen `j`, all
        // distinct and prefix-free.
        let mut keys = vec![""; 30];
        keys[5] = "j";
        let got = labels(&keys, &s);
        assert_eq!(got[5], "j");
        for (i, a) in got.iter().enumerate() {
            assert!(!a.is_empty());
            for (k, b) in got.iter().enumerate() {
                if i != k {
                    assert!(!keys_clash(a, b), "{a} vs {b} in {got:?}");
                }
            }
        }
        // Every character taken by a chosen key: the others get no label, without
        // looping forever.
        let s3 = HintSettings {
            chars: "ab".into(),
            ..settings()
        };
        assert_eq!(labels(&["a", "b", ""], &s3), ["a", "b", ""]);
        // Number mode labels are digits.
        let n = HintSettings {
            mode: HintMode::Number,
            ..settings()
        };
        assert_eq!(labels(&["", ""], &n), ["0", "1"]);
    }

    #[test]
    fn typing_a_label_opens_and_shift_or_tab_opens_in_a_new_tab() {
        let mut p = picker(marks(), false);
        assert_eq!(p.type_char('f'), open("https://www.alpha.example/a", false));
        let mut p = picker(marks(), false);
        assert_eq!(p.type_char('F'), open("https://www.alpha.example/a", true));
        let mut p = picker(marks(), true);
        assert_eq!(p.type_char('g'), open("https://beta.example/", true));
        let mut p = picker(marks(), false);
        assert_eq!(p.answer("dA"), open("https://github.com/", true));
    }

    #[test]
    fn a_chosen_key_opens_its_bookmark() {
        let mut b = marks();
        b.set_key("https://beta.example/", "be").unwrap();
        let mut p = picker(b, false);
        let l = labels_of(&p);
        assert_eq!(
            l[4],
            ("be".to_string(), "https://beta.example/".to_string())
        );
        // `b` is the start of a label, so it waits for the next character.
        assert_eq!(p.type_char('b'), Step::Stay);
        assert_eq!(p.typed(), "b");
        assert_eq!(p.visible().len(), 1, "only the rows the prefix matches");
        assert_eq!(p.type_char('e'), open("https://beta.example/", false));
    }

    #[test]
    fn folders_drill_in_and_backspace_goes_up() {
        let mut p = picker(marks(), false);
        assert_eq!(p.type_char('a'), Step::Stay);
        assert_eq!(p.place(), &Place::Folder("Work".into()));
        assert_eq!(p.title(), "Bookmarks \u{203a} Work");
        assert_eq!(
            labels_of(&p),
            [("a", "Docs"), ("s", "Jira")].map(|(a, b)| (a.to_string(), b.to_string()))
        );
        assert_eq!(p.type_char('a'), Step::Stay);
        assert_eq!(p.place(), &Place::Folder("Work/Docs".into()));
        assert_eq!(p.backspace(), Step::Stay);
        assert_eq!(p.place(), &Place::Folder("Work".into()));
        assert_eq!(p.type_char('s'), open("https://jira.example/", false));
        // Up from the quickmarks, and nothing above the top level.
        let mut p = picker(marks(), false);
        p.type_char('d');
        assert_eq!(p.place(), &Place::Quickmarks);
        assert_eq!(labels_of(&p), [("a".to_string(), "gh".to_string())]);
        p.backspace();
        assert_eq!(p.place(), &Place::Folder(String::new()));
        p.backspace();
        assert_eq!(p.place(), &Place::Folder(String::new()));
        // Backspace takes a half-typed label back first.
        let mut b = marks();
        b.set_key("https://beta.example/", "be").unwrap();
        let mut p = picker(b, false);
        p.type_char('b');
        p.backspace();
        assert_eq!(p.typed(), "");
        assert_eq!(p.visible().len(), 5);
    }

    #[test]
    fn filter_relabels_the_matches_with_numbers() {
        // `w` is no label: a filter, over the place and everything below it.
        let mut p = picker(marks(), false);
        assert_eq!(p.type_char('w'), Step::Stay);
        assert_eq!(p.filter(), Some("w"));
        assert_eq!(p.input_text(), "/w");
        p.answer("or");
        assert_eq!(
            labels_of(&p),
            [
                ("1", "Work"),
                ("2", "Work/Docs"),
                ("3", "Work \u{203a} Jira"),
                ("4", "Work/Docs \u{203a} Wiki"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        let mut p = picker(marks(), false);
        p.answer("/wiki");
        assert_eq!(
            labels_of(&p),
            [("1".to_string(), "Work/Docs \u{203a} Wiki".to_string())]
        );
        assert_eq!(p.type_char('1'), open("https://wiki.example/", false));
        // `/` starts a filter explicitly; Return opens the selected match, Shift-Return
        // in a new tab; the URL is searched too.
        let mut p = picker(marks(), false);
        p.answer("/beta");
        assert_eq!(p.accept(true), open("https://beta.example/", true));
        // Quickmarks are found from the top level.
        let mut p = picker(marks(), false);
        p.answer("/github");
        assert_eq!(p.visible()[0].kind, Kind::Quickmark);
        // Inside a folder only what is below it.
        let mut p = picker(marks(), false);
        p.answer("a/alpha");
        assert!(p.visible().is_empty());
        assert_eq!(p.accept(false), Step::Error("No match".into()));
        // Backspace empties the filter; an implicit one then ends, `/` stays until
        // the next Backspace.
        let mut p = picker(marks(), false);
        p.type_char('w');
        p.backspace();
        assert_eq!(p.filter(), None);
        assert_eq!(p.visible().len(), 5);
        p.answer("/x");
        p.backspace();
        assert_eq!(p.filter(), Some(""));
        p.backspace();
        assert_eq!(p.filter(), None);
        // A folder match is shown, not opened.
        let mut p = picker(marks(), false);
        p.answer("/docs");
        assert_eq!(p.type_char('1'), Step::Stay);
        assert_eq!(p.place(), &Place::Folder("Work/Docs".into()));
        assert_eq!(p.filter(), None);
    }

    #[test]
    fn two_digit_matches_wait_for_the_second_digit() {
        let mut b = Bookmarks::default();
        for i in 0..12 {
            b.add(
                &format!("https://x{i}.example/"),
                &format!("x{i}"),
                "",
                NOW,
                false,
            )
            .unwrap();
        }
        let mut p = Picker::new(b, Vec::new(), settings(), false);
        p.answer("/x");
        assert_eq!(p.visible().len(), 12);
        assert_eq!(p.type_char('1'), Step::Stay);
        assert_eq!(p.input_text(), "/x 1");
        assert_eq!(p.type_char('2'), open("https://x11.example/", false));
        let mut p = Picker::new(Bookmarks::default(), Vec::new(), settings(), false);
        assert!(p.is_empty());
        assert_eq!(p.accept(false), Step::Error("Nothing here".into()));
    }

    #[test]
    fn key_paths_agree_with_the_picker() {
        let mut b = marks();
        b.set_key("https://jira.example/", "j").unwrap();
        let k = key_paths(&b, 1, &settings());
        let v = |p: &[&str]| Some(p.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(k.folders.get("Work").cloned(), v(&["a"]));
        assert_eq!(k.folders.get("Work/Docs").cloned(), v(&["a", "a"]));
        assert_eq!(k.folders.get("Play").cloned(), v(&["s"]));
        assert_eq!(
            k.bookmarks.get("https://jira.example/").cloned(),
            v(&["a", "j"])
        );
        assert_eq!(
            k.bookmarks.get("https://wiki.example/").cloned(),
            v(&["a", "a", "a"])
        );
        assert_eq!(k.bookmarks.get("https://beta.example/").cloned(), v(&["g"]));
        assert_eq!(k.quickmarks, [v(&["d", "a"])]);
        // Typing a path in the picker opens that bookmark.
        for (url, path) in &k.bookmarks {
            let mut p = Picker::new(b.clone(), quick(), settings(), false);
            assert_eq!(p.answer(&path.concat()), open(url, false), "{path:?}");
        }
        let mut p = Picker::new(b.clone(), quick(), settings(), false);
        assert_eq!(p.answer("da"), open("https://github.com/", false));
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://www.example.com/x?y"), "example.com");
        assert_eq!(host_of("http://user:pw@host:8080/"), "host:8080");
        assert_eq!(host_of("ermine://start"), "start");
        assert_eq!(host_of("file:///tmp/x"), "file:///tmp/x");
    }
}
