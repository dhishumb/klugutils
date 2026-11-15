//! Hints: label generation, filtering, auto-follow and the hint session state machine.
//!
//! Port of qutebrowser's `browser/hints.py` (HintManager, WordHinter) without the DOM and
//! Qt parts. The shell finds the elements in the page and draws the labels; this module
//! decides which labels exist, which are visible, how a typed prefix narrows them and when
//! one fires. Everything the shell must do comes back as [`HintEffect`]s.

use std::collections::BTreeSet;

/// What to do with the selected element (`:hint [group] [target]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintTarget {
    Normal,
    Current,
    Tab,
    TabFg,
    TabBg,
    Window,
    Yank,
    YankPrimary,
    Run,
    Fill,
    Hover,
    RightClick,
    Download,
    Userscript,
    Spawn,
    Delete,
    /// Ermine: open the link in a new pane of the current tab (`pane-new`).
    Pane,
    /// Ermine: put the caret at the start of the element's text and enter caret mode.
    Caret,
}

impl HintTarget {
    pub const ALL: [HintTarget; 18] = [
        HintTarget::Normal,
        HintTarget::Current,
        HintTarget::Tab,
        HintTarget::TabFg,
        HintTarget::TabBg,
        HintTarget::Window,
        HintTarget::Yank,
        HintTarget::YankPrimary,
        HintTarget::Run,
        HintTarget::Fill,
        HintTarget::Hover,
        HintTarget::RightClick,
        HintTarget::Download,
        HintTarget::Userscript,
        HintTarget::Spawn,
        HintTarget::Delete,
        HintTarget::Pane,
        HintTarget::Caret,
    ];

    pub fn name(self) -> &'static str {
        match self {
            HintTarget::Normal => "normal",
            HintTarget::Current => "current",
            HintTarget::Tab => "tab",
            HintTarget::TabFg => "tab-fg",
            HintTarget::TabBg => "tab-bg",
            HintTarget::Window => "window",
            HintTarget::Yank => "yank",
            HintTarget::YankPrimary => "yank-primary",
            HintTarget::Run => "run",
            HintTarget::Fill => "fill",
            HintTarget::Hover => "hover",
            HintTarget::RightClick => "right-click",
            HintTarget::Download => "download",
            HintTarget::Userscript => "userscript",
            HintTarget::Spawn => "spawn",
            HintTarget::Delete => "delete",
            HintTarget::Pane => "pane",
            HintTarget::Caret => "caret",
        }
    }

    pub fn parse(name: &str) -> Option<HintTarget> {
        HintTarget::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Statusbar text while hinting (`HintManager.HINT_TEXTS`).
    pub fn text(self) -> &'static str {
        match self {
            HintTarget::Normal => "Follow hint",
            HintTarget::Current => "Follow hint in current tab",
            HintTarget::Tab => "Follow hint in new tab",
            HintTarget::TabFg => "Follow hint in foreground tab",
            HintTarget::TabBg => "Follow hint in background tab",
            HintTarget::Window => "Follow hint in new window",
            HintTarget::Yank => "Yank hint to clipboard",
            HintTarget::YankPrimary => "Yank hint to primary selection",
            HintTarget::Run => "Run a command on a hint",
            HintTarget::Fill => "Set hint in commandline",
            HintTarget::Hover => "Hover over a hint",
            HintTarget::RightClick => "Right-click hint",
            HintTarget::Download => "Download hint",
            HintTarget::Userscript => "Call userscript via hint",
            HintTarget::Spawn => "Spawn command via hint",
            HintTarget::Delete => "Delete an element",
            HintTarget::Pane => "Follow hint in new pane",
            HintTarget::Caret => "Place the caret at a hint",
        }
    }

    /// Targets that need a URL rather than the element itself.
    pub fn needs_url(self) -> bool {
        matches!(
            self,
            HintTarget::Yank
                | HintTarget::YankPrimary
                | HintTarget::Run
                | HintTarget::Fill
                | HintTarget::Spawn
                | HintTarget::Pane
        )
    }

    /// Targets that take extra arguments (`:hint links spawn mpv {hint-url}`).
    pub fn takes_args(self) -> bool {
        matches!(
            self,
            HintTarget::Userscript | HintTarget::Spawn | HintTarget::Run | HintTarget::Fill
        )
    }

    /// Whether `--rapid` makes sense with this target (`tabs.background` decides for `tab`).
    pub fn allows_rapid(self, tabs_background: bool) -> bool {
        match self {
            HintTarget::TabBg
            | HintTarget::Window
            | HintTarget::Run
            | HintTarget::Hover
            | HintTarget::Userscript
            | HintTarget::Spawn
            | HintTarget::Download
            | HintTarget::Normal
            | HintTarget::Current
            | HintTarget::Yank
            | HintTarget::YankPrimary
            | HintTarget::Pane => true,
            HintTarget::Tab => tabs_background,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintMode {
    Letter,
    Number,
    Word,
}

impl HintMode {
    pub fn parse(name: &str) -> Option<HintMode> {
        match name {
            "letter" => Some(HintMode::Letter),
            "number" => Some(HintMode::Number),
            "word" => Some(HintMode::Word),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoFollow {
    Always,
    UniqueMatch,
    FullMatch,
    Never,
}

impl AutoFollow {
    pub fn parse(name: &str) -> AutoFollow {
        match name {
            "always" => AutoFollow::Always,
            "full-match" => AutoFollow::FullMatch,
            "never" => AutoFollow::Never,
            _ => AutoFollow::UniqueMatch,
        }
    }
}

/// The `hints.*` settings a session needs, snapshotted when it starts.
#[derive(Clone, Debug)]
pub struct HintSettings {
    pub mode: HintMode,
    pub chars: String,
    pub min_chars: usize,
    pub scatter: bool,
    pub auto_follow: AutoFollow,
    pub auto_follow_timeout: u64,
    pub hide_unmatched_rapid_hints: bool,
}

impl Default for HintSettings {
    fn default() -> Self {
        Self {
            mode: HintMode::Letter,
            chars: "asdfghjkl".into(),
            min_chars: 1,
            scatter: true,
            auto_follow: AutoFollow::UniqueMatch,
            auto_follow_timeout: 0,
            hide_unmatched_rapid_hints: true,
        }
    }
}

/// Element position in CSS pixels, relative to the viewport at discovery time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ElemRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ElemRect {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// A hintable element as found by the page script (`webelem.js` port).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HintElem {
    /// Id in the page script's element table.
    pub id: u32,
    /// Lower-case tag name.
    pub tag: String,
    /// Text content (what qutebrowser's `str(elem)` gives: used for filtering).
    pub text: String,
    pub attrs: Vec<(String, String)>,
    /// Resolved `href`/`src`, if the element has one.
    pub url: Option<String>,
    pub rect: ElemRect,
    pub editable: bool,
    pub is_link: bool,
}

impl HintElem {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// One drawn label.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// The hint string (what the user types; lower case even with `hints.uppercase`).
    pub string: String,
    /// Index into the session's elements.
    pub elem: usize,
    /// In the current label map (number mode drops filtered-out labels from it).
    pub active: bool,
    pub visible: bool,
    /// Bytes of `string` matched by the typed prefix (highlighted).
    pub matched: usize,
}

/// Everything `:hint` was called with.
#[derive(Clone, Debug)]
pub struct HintContext {
    pub target: HintTarget,
    pub rapid: bool,
    pub first: bool,
    pub add_history: bool,
    pub args: Vec<String>,
    pub baseurl: String,
}

/// What the shell must do after a session method ran, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum HintEffect {
    /// Rebind the hint key parser to these strings.
    Bindings {
        strings: Vec<String>,
        preserve_filter: bool,
    },
    /// Labels changed (text, visibility): redraw from `labels()`.
    Labels,
    /// Leave hint mode (`maybe`).
    Leave(String),
    /// Inhibit normal mode for this long (auto-follow, `hints.auto_follow_timeout`).
    InhibitNormal(u64),
    /// Act on this element. Carries copies so it survives leaving the mode.
    Fire {
        elem: HintElem,
        target: HintTarget,
        rapid: bool,
        add_history: bool,
        args: Vec<String>,
        baseurl: String,
        /// Whether this is the first follow of the session (rapid yank appends after it).
        first_run: bool,
    },
    Error(String),
}

/// A running hint session (qutebrowser's `HintContext` plus the manager logic).
pub struct HintSession {
    ctx: HintContext,
    settings: HintSettings,
    elems: Vec<HintElem>,
    labels: Vec<Label>,
    filterstr: Option<String>,
    to_follow: Option<String>,
    first_run: bool,
}

impl HintSession {
    /// Start a session: computes the labels. Returns the effects to apply before entering
    /// hint mode. `words` is required for word mode (the shell reads the dictionary).
    pub fn new(
        ctx: HintContext,
        settings: HintSettings,
        elems: Vec<HintElem>,
        words: Option<&WordHinter>,
    ) -> Result<(HintSession, Vec<HintEffect>), String> {
        if elems.is_empty() {
            return Err("No elements found.".into());
        }
        let mut effects = Vec::new();
        let mut settings = settings;
        let strings = match settings.mode {
            HintMode::Word => {
                let result = match words {
                    Some(w) => w.hint(&elems),
                    None => Err("Word hints need a dictionary (hints.dictionary).".to_string()),
                };
                match result {
                    Ok(s) => s,
                    Err(e) => {
                        // qutebrowser falls back to letter hints after showing the error.
                        effects.push(HintEffect::Error(e));
                        settings.mode = HintMode::Letter;
                        hint_strings(elems.len(), &settings)
                    }
                }
            }
            _ => hint_strings(elems.len(), &settings),
        };
        let labels = strings
            .iter()
            .enumerate()
            .map(|(i, s)| Label {
                string: s.clone(),
                elem: i,
                active: true,
                visible: true,
                matched: 0,
            })
            .collect();
        effects.push(HintEffect::Bindings {
            strings,
            preserve_filter: false,
        });
        effects.push(HintEffect::Labels);
        Ok((
            Self {
                ctx,
                settings,
                elems,
                labels,
                filterstr: None,
                to_follow: None,
                first_run: true,
            },
            effects,
        ))
    }

    pub fn context(&self) -> &HintContext {
        &self.ctx
    }

    pub fn settings(&self) -> &HintSettings {
        &self.settings
    }

    pub fn elems(&self) -> &[HintElem] {
        &self.elems
    }

    pub fn labels(&self) -> &[Label] {
        &self.labels
    }

    pub fn is_number_mode(&self) -> bool {
        self.settings.mode == HintMode::Number
    }

    /// Statusbar text (`HintManager._get_text`).
    pub fn status_text(&self) -> String {
        let mut text = self.ctx.target.text().to_string();
        if self.ctx.rapid {
            text.push_str(" (rapid mode)");
        }
        text.push_str("...");
        text
    }

    /// Effects once hint mode is entered: `--first` fires the first element, otherwise
    /// `hints.auto_follow = always` may fire a lone one.
    pub fn after_enter(&mut self) -> Vec<HintEffect> {
        if self.ctx.first {
            let first = self.labels[0].string.clone();
            return self.fire(&first);
        }
        self.handle_auto_follow("", "", None)
    }

    /// A new partial keystring was typed (letter mode prefix, or a number).
    pub fn handle_partial_key(&mut self, keystr: &str) -> Vec<HintEffect> {
        let hide_unmatched = !self.ctx.rapid || self.settings.hide_unmatched_rapid_hints;
        for label in self.labels.iter_mut().filter(|l| l.active) {
            if label.string.starts_with(keystr) {
                label.matched = keystr.len();
                label.visible = true;
            } else if hide_unmatched {
                label.visible = false;
            }
        }
        let mut effects = vec![HintEffect::Labels];
        effects.extend(self.handle_auto_follow(keystr, "", None));
        effects
    }

    /// Filter displayed hints by element text (number mode), or re-apply the previous filter
    /// (`None`; used after a rapid-mode follow).
    pub fn filter_hints(&mut self, filterstr: Option<&str>) -> Vec<HintEffect> {
        let filter = match filterstr {
            Some(f) => {
                self.filterstr = Some(f.to_string());
                Some(f.to_string())
            }
            None => self.filterstr.clone(),
        };
        let mut visible = Vec::new();
        for (i, label) in self.labels.iter_mut().enumerate() {
            let text = &self.elems[label.elem].text;
            if filter_matches(filter.as_deref(), text) {
                visible.push(i);
                label.visible = true;
            } else {
                label.visible = false;
            }
        }
        let mut effects = Vec::new();
        if visible.is_empty() {
            effects.push(HintEffect::Leave("all filtered".into()));
            return effects;
        }
        if self.settings.mode == HintMode::Number {
            let strings = hint_strings(visible.len(), &self.settings);
            for label in &mut self.labels {
                label.active = false;
            }
            for (i, s) in visible.iter().zip(strings.iter()) {
                let label = &mut self.labels[*i];
                label.string = s.clone();
                label.matched = 0;
                label.active = true;
            }
            effects.push(HintEffect::Bindings {
                strings,
                preserve_filter: true,
            });
            effects.push(HintEffect::Labels);
            if filterstr.is_some() {
                let f = self.filterstr.clone().unwrap_or_default();
                let active: Vec<usize> = visible;
                effects.extend(self.handle_auto_follow("", &f, Some(active)));
            }
        } else {
            effects.push(HintEffect::Labels);
        }
        effects
    }

    /// `:hint-follow [--select] [keystring]`.
    pub fn follow_hint(
        &mut self,
        select: bool,
        keystring: Option<&str>,
    ) -> Result<Vec<HintEffect>, String> {
        let keystring = match keystring {
            None => match &self.to_follow {
                None => return Err("No hint to follow".into()),
                Some(_) if select => return Err("Can't use --select without hint.".into()),
                Some(k) => k.clone(),
            },
            Some(k) => {
                if !self.labels.iter().any(|l| l.active && l.string == k) {
                    return Err(format!("No hint {k}!"));
                }
                k.to_string()
            }
        };
        Ok(if select {
            self.handle_partial_key(&keystring)
        } else {
            self.fire(&keystring)
        })
    }

    /// Fire a completed hint: leave the mode (or reset in rapid mode) and act on the element.
    pub fn fire(&mut self, keystr: &str) -> Vec<HintEffect> {
        let Some(idx) = self
            .labels
            .iter()
            .position(|l| l.active && l.string == keystr)
        else {
            return vec![HintEffect::Error(format!("No hint {keystr}!"))];
        };
        let elem = self.elems[self.labels[idx].elem].clone();
        let mut effects = Vec::new();
        if !self.ctx.rapid {
            effects.push(HintEffect::Leave("followed".into()));
        } else {
            effects.extend(self.filter_hints(None));
            for label in self.labels.iter_mut().filter(|l| l.active) {
                label.matched = 0;
            }
            effects.push(HintEffect::Labels);
        }
        effects.push(HintEffect::Fire {
            elem,
            target: self.ctx.target,
            rapid: self.ctx.rapid,
            add_history: self.ctx.add_history,
            args: self.ctx.args.clone(),
            baseurl: self.ctx.baseurl.clone(),
            first_run: self.first_run,
        });
        self.first_run = false;
        effects
    }

    pub fn first_run(&self) -> bool {
        self.first_run
    }

    /// `HintManager._handle_auto_follow`: with exactly one visible label, follow it
    /// depending on `hints.auto_follow`.
    fn handle_auto_follow(
        &mut self,
        keystr: &str,
        filterstr: &str,
        visible: Option<Vec<usize>>,
    ) -> Vec<HintEffect> {
        let visible: Vec<usize> = match visible {
            Some(v) => v,
            None => self
                .labels
                .iter()
                .enumerate()
                .filter(|(_, l)| l.active && l.visible)
                .map(|(i, _)| i)
                .collect(),
        };
        if visible.len() != 1 {
            return Vec::new();
        }
        let only = visible[0];
        let string = self.labels[only].string.clone();
        let follow = match self.settings.auto_follow {
            AutoFollow::Always => true,
            AutoFollow::UniqueMatch => !keystr.is_empty() || !filterstr.is_empty(),
            AutoFollow::FullMatch => {
                let elemstr = &self.elems[self.labels[only].elem].text;
                keystr == string || filter_matches_exactly(filterstr, elemstr)
            }
            AutoFollow::Never => {
                self.to_follow = Some(string.clone());
                false
            }
        };
        if !follow {
            return Vec::new();
        }
        let mut effects = vec![HintEffect::InhibitNormal(self.settings.auto_follow_timeout)];
        effects.extend(self.fire(&string));
        effects
    }
}

/// `HintManager._filter_matches`: every word of the filter occurs in the element text.
pub fn filter_matches(filterstr: Option<&str>, elemstr: &str) -> bool {
    let Some(filterstr) = filterstr else {
        return true;
    };
    let elemstr = elemstr.to_lowercase();
    filterstr
        .to_lowercase()
        .split_whitespace()
        .all(|w| elemstr.contains(w))
}

pub fn filter_matches_exactly(filterstr: &str, elemstr: &str) -> bool {
    filterstr.to_lowercase() == elemstr.to_lowercase()
}

/// `HintManager._hint_strings` for letter and number mode.
pub fn hint_strings(count: usize, settings: &HintSettings) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let chars: Vec<char> = if settings.mode == HintMode::Number {
        "0123456789".chars().collect()
    } else {
        settings.chars.chars().collect()
    };
    let chars = if chars.len() < 2 {
        "asdfghjkl".chars().collect()
    } else {
        chars
    };
    if settings.scatter && settings.mode != HintMode::Number {
        hint_scattered(settings.min_chars, &chars, count)
    } else {
        hint_linear(settings.min_chars, &chars, count)
    }
}

/// `max(1, ceil(log(number, base)))` in integer arithmetic.
pub fn ceil_log(number: usize, base: usize) -> usize {
    assert!(number >= 1 && base >= 2, "math domain error");
    let mut result = 1;
    let mut accum = base;
    while accum < number {
        result += 1;
        accum *= base;
    }
    result
}

/// Scattered labels of variable length (like Vimium): as many short ones as fit.
fn hint_scattered(min_chars: usize, chars: &[char], count: usize) -> Vec<String> {
    let needed = min_chars.max(ceil_log(count, chars.len()));
    let short_count = if needed > min_chars && needed > 1 {
        let total_space = chars.len().pow(needed as u32);
        (total_space - count) / (chars.len() - 1)
    } else {
        0
    };
    let long_count = count - short_count;
    let mut strings = Vec::with_capacity(count);
    if needed > 1 {
        for i in 0..short_count {
            strings.push(number_to_hint_str(i, chars, needed - 1));
        }
    }
    let start = short_count * chars.len();
    for i in start..start + long_count {
        strings.push(number_to_hint_str(i, chars, needed));
    }
    shuffle_hints(strings, chars.len())
}

/// Linear labels of constant length (like dwb).
fn hint_linear(min_chars: usize, chars: &[char], count: usize) -> Vec<String> {
    let needed = min_chars.max(ceil_log(count, chars.len()));
    (0..count)
        .map(|i| number_to_hint_str(i, chars, needed))
        .collect()
}

/// Spread labels so that those starting with the same character are far apart.
fn shuffle_hints(hints: Vec<String>, length: usize) -> Vec<String> {
    let mut buckets: Vec<Vec<String>> = (0..length).map(|_| Vec::new()).collect();
    for (i, hint) in hints.into_iter().enumerate() {
        buckets[i % length].push(hint);
    }
    let mut result = Vec::new();
    while !buckets.is_empty() {
        for bucket in &mut buckets {
            if let Some(h) = bucket.pop() {
                result.push(h);
            }
        }
        buckets.retain(|b| !b.is_empty());
    }
    result
}

/// Convert a number into a hint string over `chars`, zero-padded to `digits`.
fn number_to_hint_str(mut number: usize, chars: &[char], digits: usize) -> String {
    let base = chars.len();
    let mut hintstr = Vec::new();
    loop {
        let remainder = number % base;
        hintstr.insert(0, chars[remainder]);
        number -= remainder;
        number /= base;
        if number == 0 {
            break;
        }
    }
    while hintstr.len() < digits {
        hintstr.insert(0, chars[0]);
    }
    hintstr.into_iter().collect()
}

/// Word hints: labels taken from the element's own words, with dictionary words as fallback.
#[derive(Clone, Debug, Default)]
pub struct WordHinter {
    words: Vec<String>,
}

impl WordHinter {
    /// Build from the contents of `hints.dictionary` (one word per line): words of up to
    /// four lower-case ASCII letters, none a prefix of another.
    pub fn from_dictionary(text: &str) -> WordHinter {
        let mut hints: BTreeSet<String> = BTreeSet::new();
        for line in text.lines() {
            let word = line.trim_end().to_lowercase();
            if word.len() > 4 || word.is_empty() || !word.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }
            for i in 1..word.len() {
                hints.remove(&word[..i]);
            }
            hints.insert(word);
        }
        WordHinter {
            words: hints.into_iter().collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Words from an element's attributes and text, in qutebrowser's order.
    fn extract_tag_words(elem: &HintElem) -> Vec<String> {
        let last_segment = |v: &str| v.rsplit('/').next().unwrap_or("").to_string();
        let attrs: &[&str] = match elem.tag.as_str() {
            "img" => &["alt", "title", "src"],
            "a" => &["title", "href", "text"],
            "input" | "textarea" => &["name", "placeholder"],
            "button" => &["text"],
            _ => &[],
        };
        attrs
            .iter()
            .filter_map(|attr| match *attr {
                "text" => Some(elem.text.clone()),
                "src" | "href" => elem.attr(attr).map(last_segment),
                a => elem.attr(a).map(str::to_string),
            })
            .collect()
    }

    /// The first run of three or more letters, if it is five to seven letters long.
    fn tag_words_to_hints(words: Vec<String>) -> Vec<String> {
        words
            .into_iter()
            .filter(|w| !w.is_empty())
            .filter_map(|candidate| {
                let bytes = candidate.as_bytes();
                let mut i = 0;
                while i < bytes.len() {
                    if bytes[i].is_ascii_alphabetic() {
                        let start = i;
                        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        if i - start >= 3 {
                            return (4 < i - start && i - start < 8)
                                .then(|| candidate[start..i].to_lowercase());
                        }
                    } else {
                        i += 1;
                    }
                }
                None
            })
            .collect()
    }

    fn any_prefix(hint: &str, existing: &BTreeSet<String>) -> bool {
        existing
            .iter()
            .any(|e| hint.starts_with(e.as_str()) || e.starts_with(hint))
    }

    /// Labels for `elems`, in order. Fails when the dictionary runs out.
    pub fn hint(&self, elems: &[HintElem]) -> Result<Vec<String>, String> {
        let mut hints = Vec::with_capacity(elems.len());
        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut fallback = self.words.iter();
        for elem in elems {
            let own = Self::tag_words_to_hints(Self::extract_tag_words(elem));
            let hint = own
                .into_iter()
                .find(|h| !Self::any_prefix(h, &used))
                .or_else(|| {
                    fallback
                        .by_ref()
                        .find(|h| !Self::any_prefix(h, &used))
                        .cloned()
                });
            let Some(hint) = hint else {
                return Err("Not enough words in the dictionary.".into());
            };
            used.insert(hint.clone());
            hints.push(hint);
        }
        Ok(hints)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elems(n: usize) -> Vec<HintElem> {
        (0..n)
            .map(|i| HintElem {
                id: i as u32,
                tag: "a".into(),
                text: format!("link {i}"),
                url: Some(format!("https://example.org/{i}")),
                ..Default::default()
            })
            .collect()
    }

    fn settings(mode: HintMode, chars: &str, min_chars: usize, scatter: bool) -> HintSettings {
        HintSettings {
            mode,
            chars: chars.into(),
            min_chars,
            scatter,
            ..Default::default()
        }
    }

    fn check_strings(strings: &[String], count: usize, min_chars: usize) {
        assert_eq!(strings.len(), count);
        let set: BTreeSet<&String> = strings.iter().collect();
        assert_eq!(set.len(), count, "labels must be unique");
        for s in strings {
            assert!(s.len() >= min_chars, "{s} shorter than {min_chars}");
            for other in strings {
                assert!(
                    s == other || !other.starts_with(s.as_str()),
                    "{s} is a prefix of {other}"
                );
            }
        }
    }

    // test_hints.py: TestHintStrings
    #[test]
    fn hint_strings_scattered_and_linear() {
        for count in [1, 2, 9, 10, 11, 50, 81, 82, 100, 500] {
            for min_chars in [1, 2, 3] {
                for scatter in [true, false] {
                    let s = hint_strings(
                        count,
                        &settings(HintMode::Letter, "asdfghjkl", min_chars, scatter),
                    );
                    check_strings(&s, count, min_chars);
                }
            }
        }
    }

    #[test]
    fn number_mode_uses_digits_linearly() {
        let s = hint_strings(12, &settings(HintMode::Number, "asdf", 1, true));
        assert_eq!(s[0], "00");
        assert_eq!(s[11], "11");
        check_strings(&s, 12, 1);
    }

    #[test]
    fn scatter_prefers_short_labels() {
        // 10 elements over 9 chars: 8 one-char labels plus 2 two-char ones (Vimium style).
        let s = hint_strings(10, &settings(HintMode::Letter, "asdfghjkl", 1, true));
        assert_eq!(s.iter().filter(|s| s.len() == 1).count(), 8);
        assert_eq!(s.iter().filter(|s| s.len() == 2).count(), 2);
        let s = hint_strings(10, &settings(HintMode::Letter, "asdfghjkl", 1, false));
        assert!(s.iter().all(|s| s.len() == 2));
    }

    #[test]
    fn ceil_log_matches_python() {
        assert_eq!(ceil_log(1, 9), 1);
        assert_eq!(ceil_log(9, 9), 1);
        assert_eq!(ceil_log(10, 9), 2);
        assert_eq!(ceil_log(81, 9), 2);
        assert_eq!(ceil_log(82, 9), 3);
    }

    #[test]
    fn number_to_hint_str_pads() {
        let chars: Vec<char> = "asdf".chars().collect();
        assert_eq!(number_to_hint_str(0, &chars, 2), "aa");
        assert_eq!(number_to_hint_str(5, &chars, 2), "ss");
        assert_eq!(number_to_hint_str(17, &chars, 1), "sas");
    }

    fn session(n: usize, settings: HintSettings) -> (HintSession, Vec<HintEffect>) {
        HintSession::new(
            HintContext {
                target: HintTarget::Normal,
                rapid: false,
                first: false,
                add_history: false,
                args: vec![],
                baseurl: "https://example.org/".into(),
            },
            settings,
            elems(n),
            None,
        )
        .unwrap()
    }

    #[test]
    fn empty_page_is_an_error() {
        let r = HintSession::new(
            HintContext {
                target: HintTarget::Normal,
                rapid: false,
                first: false,
                add_history: false,
                args: vec![],
                baseurl: String::new(),
            },
            HintSettings::default(),
            vec![],
            None,
        );
        assert_eq!(r.err().as_deref(), Some("No elements found."));
    }

    #[test]
    fn partial_key_hides_non_matching_and_unique_match_follows() {
        let (mut s, effects) = session(10, settings(HintMode::Letter, "asdfghjkl", 1, false));
        assert!(matches!(&effects[0], HintEffect::Bindings { strings, .. } if strings.len() == 10));
        let fx = s.handle_partial_key("a");
        assert_eq!(fx, vec![HintEffect::Labels]);
        let visible: Vec<&Label> = s.labels().iter().filter(|l| l.visible).collect();
        assert_eq!(visible.len(), 9);
        assert!(visible.iter().all(|l| l.matched == 1));
        // "as" is unique: auto-follow (unique-match) fires it and leaves the mode.
        let fx = s.handle_partial_key("as");
        assert!(fx.contains(&HintEffect::Leave("followed".into())));
        assert!(
            fx.iter()
                .any(|e| matches!(e, HintEffect::Fire { elem, .. } if elem.text == "link 1"))
        );
        assert!(fx.contains(&HintEffect::InhibitNormal(0)));
    }

    #[test]
    fn auto_follow_never_waits_for_enter() {
        let mut st = settings(HintMode::Letter, "asdfghjkl", 1, false);
        st.auto_follow = AutoFollow::Never;
        let (mut s, _) = session(10, st);
        let fx = s.handle_partial_key("as");
        assert_eq!(fx, vec![HintEffect::Labels]);
        let fx = s.follow_hint(false, None).unwrap();
        assert!(
            fx.iter()
                .any(|e| matches!(e, HintEffect::Fire { elem, .. } if elem.text == "link 1"))
        );
    }

    #[test]
    fn follow_hint_errors() {
        let (mut s, _) = session(3, settings(HintMode::Letter, "asdfghjkl", 1, false));
        assert_eq!(s.follow_hint(false, None).unwrap_err(), "No hint to follow");
        assert_eq!(s.follow_hint(false, Some("zz")).unwrap_err(), "No hint zz!");
        let fx = s.follow_hint(true, Some("s")).unwrap();
        // --select only highlights; with unique-match it then auto-follows.
        assert!(fx.iter().any(|e| matches!(e, HintEffect::Fire { .. })));
    }

    #[test]
    fn always_follows_single_element_on_enter() {
        let mut st = settings(HintMode::Letter, "asdfghjkl", 1, false);
        st.auto_follow = AutoFollow::Always;
        let (mut s, _) = session(1, st);
        let fx = s.after_enter();
        assert!(fx.iter().any(|e| matches!(e, HintEffect::Fire { .. })));
    }

    #[test]
    fn first_fires_first_label() {
        let (mut s, _) = session(5, settings(HintMode::Letter, "asdfghjkl", 1, true));
        let mut ctx = s.context().clone();
        ctx.first = true;
        s.ctx = ctx;
        let fx = s.after_enter();
        assert!(
            fx.iter()
                .any(|e| matches!(e, HintEffect::Fire { elem, .. } if elem.text == "link 0"))
        );
    }

    #[test]
    fn number_mode_filter_renumbers() {
        let (mut s, _) = session(12, settings(HintMode::Number, "", 1, true));
        let fx = s.filter_hints(Some("link 1"));
        // "link 1", "link 10", "link 11" match.
        let active: Vec<&Label> = s.labels().iter().filter(|l| l.active).collect();
        assert_eq!(active.len(), 3);
        assert_eq!(
            active.iter().map(|l| l.string.as_str()).collect::<Vec<_>>(),
            vec!["0", "1", "2"]
        );
        assert!(
            matches!(&fx[0], HintEffect::Bindings { strings, preserve_filter: true } if strings == &["0", "1", "2"])
        );
        assert!(s.labels().iter().filter(|l| !l.active).all(|l| !l.visible));
        // Narrow to one: unique-match follows.
        let fx = s.filter_hints(Some("link 11"));
        assert!(
            fx.iter()
                .any(|e| matches!(e, HintEffect::Fire { elem, .. } if elem.text == "link 11"))
        );
    }

    #[test]
    fn filtering_everything_leaves() {
        let (mut s, _) = session(3, settings(HintMode::Number, "", 1, true));
        assert_eq!(
            s.filter_hints(Some("nothing")),
            vec![HintEffect::Leave("all filtered".into())]
        );
    }

    #[test]
    fn rapid_fire_keeps_mode_and_resets() {
        let mut st = settings(HintMode::Letter, "asdfghjkl", 1, false);
        st.auto_follow = AutoFollow::Never;
        let (mut s, _) = session(10, st);
        s.ctx.rapid = true;
        s.handle_partial_key("a");
        let fx = s.fire("as");
        assert!(!fx.iter().any(|e| matches!(e, HintEffect::Leave(_))));
        assert!(
            fx.iter()
                .any(|e| matches!(e, HintEffect::Fire { rapid: true, .. }))
        );
        assert!(s.labels().iter().all(|l| l.visible && l.matched == 0));
        assert!(!s.first_run());
    }

    #[test]
    fn filter_matches_words() {
        assert!(filter_matches(Some("foo bar"), "Bar and Foo"));
        assert!(!filter_matches(Some("baz"), "Bar and Foo"));
        assert!(filter_matches(None, "anything"));
        assert!(filter_matches_exactly("Foo", "foo"));
    }

    // test_hints.py: TestWordHints
    #[test]
    fn word_hinter_dictionary() {
        let w = WordHinter::from_dictionary("Apple\nbanana\nkiwi\nkiw\nfig\nfigs\nnope!\n");
        // An earlier word that is a prefix of a later one is dropped ("fig" by "figs"); a
        // later shorter word stays ("kiw" after "kiwi"), as in qutebrowser. Word lists are
        // sorted, so prefixes come first in practice.
        assert_eq!(w.words, vec!["figs", "kiw", "kiwi"]);
    }

    #[test]
    fn word_hints_prefer_element_words() {
        let w = WordHinter::from_dictionary("aaaa\nbbbb\ncccc\n");
        let mut es = elems(3);
        es[0].attrs = vec![("title".into(), "Ermine browser".into())];
        es[1].attrs = vec![("href".into(), "https://x.org/path/images".into())];
        es[2].tag = "div".into();
        let hints = w.hint(&es).unwrap();
        assert_eq!(hints, vec!["ermine", "images", "aaaa"]);
        let too_many = elems(10);
        assert_eq!(
            w.hint(&too_many).unwrap_err(),
            "Not enough words in the dictionary."
        );
    }

    #[test]
    fn word_hint_length_window() {
        assert_eq!(
            WordHinter::tag_words_to_hints(vec![
                "abc".into(),
                "abcde".into(),
                "abcdefgh".into(),
                "12 hello".into(),
                "ab cdefg".into(),
            ]),
            vec!["abcde", "hello", "cdefg"]
        );
    }

    #[test]
    fn targets_round_trip() {
        for t in HintTarget::ALL {
            assert_eq!(HintTarget::parse(t.name()), Some(t));
        }
        assert!(HintTarget::Tab.allows_rapid(true));
        assert!(!HintTarget::Tab.allows_rapid(false));
        assert!(!HintTarget::Fill.allows_rapid(true));
        // `caret` acts on the element (no URL, no arguments) and leaves hint mode.
        assert_eq!(HintTarget::parse("caret"), Some(HintTarget::Caret));
        assert!(!HintTarget::Caret.needs_url());
        assert!(!HintTarget::Caret.takes_args());
        assert!(!HintTarget::Caret.allows_rapid(true));
    }
}
