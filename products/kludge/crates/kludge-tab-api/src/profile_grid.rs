//! The profile grid: one [`EnvProfile`] as two foldable sections,
//! `[http]` and `[env]`, of `KEY  value  [secret]` rows - shared by the
//! Settings tab (the Profiles branch) and the HTTP tab (its sidebar's
//! Profiles view), so neither tab depends on the other.
//!
//! The grid owns the model (stored + working copy, reveals, cursor,
//! range, folds), the keys that edit it, its drawing, and its popups
//! (the compact [`Form`], a confirm). Anything that touches the store or
//! the disk is handed back as a [`GridOutcome`] for the host to run off
//! the render path: import / export paths, new / clone / delete of a
//! profile. Keys the grid doesn't own (`w` save, `R` raw, `u` history,
//! `s` / `c`, focus moves) come back [`GridOutcome::Ignored`].
//!
//! Secrets never reach the screen: `********` until `v` reveals them in
//! this view, a hidden secret's edit starts empty, a secret-looking
//! key's value is typed as `*`s, and notes name keys, never values. `y`
//! copies the real value.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent};
use kludge_profiles::{
    EnvProfile, EnvVar, MASK, Section, SectionedDotenv, is_secret_key, is_valid_key,
    is_valid_profile_name, parse_sections, to_dotenv, to_sectioned_dotenv,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::form::{Form, FormOutcome};

/// The clipboard, behind a trait so tests never touch the real one.
pub trait Clip {
    /// The clipboard's text.
    fn get(&mut self) -> Result<String, String>;
    /// Replace the clipboard's text.
    fn set(&mut self, text: &str) -> Result<(), String>;
}

/// One row of the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridRow {
    /// `- [http]  3 vars`; `Enter` / `za` folds it.
    Header(Section),
    /// Var `idx` of the section.
    Var(Section, usize),
}

impl GridRow {
    /// The section the row belongs to.
    pub fn section(self) -> Section {
        match self {
            GridRow::Header(s) | GridRow::Var(s, _) => s,
        }
    }
}

/// What a key asks of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridOutcome {
    /// Not a grid key here: the host may handle it.
    Ignored,
    /// Done (maybe with a [`ProfileGrid::take_note`]).
    Handled,
    /// `I`: read `path` (as typed; the host resolves it) off-thread, parse
    /// it with `parse_sections(text, section)` (a file with `# [http]` /
    /// `# [env]` markers splits by them; otherwise every pair goes to
    /// `section`), then call [`ProfileGrid::offer_import`].
    Import { path: String, section: Section },
    /// `E`: write `text` (real values) to `path`.
    Export {
        path: String,
        text: String,
        count: usize,
    },
    /// `n`: create an empty profile (name already validated).
    NewProfile(String),
    /// `C`: create `name` with this profile's vars (both parts).
    CloneProfile(String),
    /// `D` (confirmed): delete this profile.
    DeleteProfile,
}

enum FormKind {
    Add(Section),
    Edit {
        section: Section,
        key: String,
        hidden: bool,
    },
    Import {
        /// The part field still follows the path (`http` in the file
        /// name -> `http`); the user typing in it stops that.
        auto_part: bool,
    },
    Export,
    New,
    Clone,
}

enum ConfirmKind {
    Delete(Vec<(Section, String)>),
    DeleteProfile,
    Import {
        path: String,
        parsed: SectionedDotenv,
    },
}

enum Popup {
    Form(FormKind, Form),
    Confirm(ConfirmKind, String),
}

/// How the host wants the grid drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct GridView {
    /// The grid has keyboard focus (cursor drawn).
    pub focused: bool,
    /// This profile is the session's active one.
    pub active: bool,
}

/// One open profile.
pub struct ProfileGrid {
    pub name: String,
    /// As stored.
    pub saved: EnvProfile,
    /// The working copy the keys edit; the host saves it (`w`).
    pub work: EnvProfile,
    /// Secrets shown in clear in this view (`v`), never stored.
    pub revealed: HashSet<(Section, String)>,
    /// Index into [`ProfileGrid::rows`].
    pub cursor: usize,
    scroll: usize,
    /// `V`: the other end of the selected range (a row index).
    pub anchor: Option<usize>,
    pub folded: HashSet<Section>,
    popup: Option<Popup>,
    z_pending: bool,
    note: Option<(String, bool)>,
    /// [`ProfileGrid::single`]: the one part shown, its label and the
    /// owner's kind for the title (`collection`).
    only: Option<(Section, String, String)>,
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

fn key_list(keys: &[String]) -> String {
    let mut s = keys.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
    if keys.len() > 4 {
        s.push_str(&format!(" and {} more", keys.len() - 4));
    }
    s
}

/// `s` clipped to `n` chars with a trailing `...`.
pub fn clip_to(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else if n <= 3 {
        s.chars().take(n).collect()
    } else {
        let mut out: String = s.chars().take(n - 3).collect();
        out.push_str("...");
        out
    }
}

/// What the grid draws for a placeholder's value: a key created in
/// another profile, copied here empty, meaning nothing until filled.
pub const PLACEHOLDER_TEXT: &str = "(unset)";

/// The grid's own keys as `HereKey` rows (`(key, short, full)`), then the
/// host's rows: the one source of every host's profile-grid
/// `HelpTable` (the Settings tab's profile grid, the HTTP tab's Profiles
/// grid). `keys: profile_grid_keys![("w", "save", "...")]`.
#[macro_export]
macro_rules! profile_grid_keys {
    ($($host:expr),* $(,)?) => {
        &[
            (
                "j / k  g / G",
                "move",
                "The vars, [http] then [env] (section headers included); Home / End too, PgUp / PgDn a page",
            ),
            (
                "Enter",
                "edit",
                "Edit the value (a hidden secret starts empty: Esc keeps it); on a header, fold",
            ),
            (
                "a",
                "add",
                "Add a var under the cursor's section; in a profile, w then adds the new key, empty and (unset), to every other profile but shared",
            ),
            ("d", "delete", "Delete the var, or the V range (y confirms)"),
            (
                "y / p",
                "yank / paste",
                "Yank the real value (a V range: KEY=value lines); paste a value, or .env lines as new vars",
            ),
            (
                "V",
                "range",
                "Start / end a range (j / k extend it); Esc clears it",
            ),
            (
                "S / v",
                "secret / reveal",
                "Toggle secret on the var or range; reveal / hide the value (this view only)",
            ),
            (
                "zc / zo / za",
                "fold",
                "Close / open / toggle the section's fold",
            ),
            (
                "I / E",
                "import / export",
                "Import a .env file (asks http or env; http in the name picks http) / export http, env or all to a .env file",
            ),
            (
                "n / C / D",
                "new / clone / delete",
                "A new profile / a copy of this one / delete it",
            ),
            $($host),*
        ]
    };
}

impl ProfileGrid {
    /// Open `p` (stored and working copy alike).
    pub fn new(p: EnvProfile) -> Self {
        Self {
            name: p.name.clone(),
            saved: p.clone(),
            work: p,
            revealed: HashSet::new(),
            cursor: 0,
            scroll: 0,
            anchor: None,
            folded: HashSet::new(),
            popup: None,
            z_pending: false,
            note: None,
            only: None,
        }
    }

    /// One part only, headed `[label]` and titled `<owner>: <name>` - the
    /// HTTP tab's collection vars. The profile-level keys (`I`, `E`, `n`,
    /// `C`, `D`) are not the grid's there (they come back `Ignored`), and
    /// a multi-line paste lands every pair in that part.
    pub fn single(p: EnvProfile, section: Section, owner: &str, label: &str) -> Self {
        let mut g = Self::new(p);
        g.only = Some((section, label.to_string(), owner.to_string()));
        g
    }

    fn sections(&self) -> Vec<Section> {
        match &self.only {
            Some((s, _, _)) => vec![*s],
            None => Section::ALL.to_vec(),
        }
    }

    /// The name a part is shown under (`http`, `env`, or the
    /// [`ProfileGrid::single`] label).
    pub fn label_of(&self, s: Section) -> String {
        match &self.only {
            Some((_, label, _)) => label.clone(),
            None => s.label().to_string(),
        }
    }

    /// The working copy's vars differ from the stored ones.
    pub fn dirty(&self) -> bool {
        !self.work.same_vars(&self.saved)
    }

    /// The last note (status-line text, `true` = an error), taken.
    pub fn take_note(&mut self) -> Option<(String, bool)> {
        self.note.take()
    }

    fn info(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), false));
    }

    fn error(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), true));
    }

    /// A popup, a pending `z` or a `V` range is up: every key is ours.
    pub fn captures_input(&self) -> bool {
        self.popup.is_some() || self.z_pending || self.anchor.is_some()
    }

    /// A form or confirm is open.
    pub fn has_popup(&self) -> bool {
        self.popup.is_some()
    }

    /// Adopt `p` as both the stored and the working copy (a re-read of a
    /// clean profile, a restore), keeping the cursor in range.
    pub fn replace(&mut self, p: EnvProfile) {
        self.name = p.name.clone();
        self.saved = p.clone();
        self.work = p;
        self.clamp();
    }

    /// The rows in display order, folds applied.
    pub fn rows(&self) -> Vec<GridRow> {
        let mut out = Vec::new();
        for s in self.sections() {
            out.push(GridRow::Header(s));
            if !self.folded.contains(&s) {
                out.extend((0..self.work.vars(s).len()).map(|i| GridRow::Var(s, i)));
            }
        }
        out
    }

    fn clamp(&mut self) {
        let n = self.rows().len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        if let Some(a) = self.anchor {
            self.anchor = Some(a.min(n.saturating_sub(1)));
        }
    }

    /// The cursor's row.
    pub fn current_row(&self) -> Option<GridRow> {
        self.rows().get(self.cursor).copied()
    }

    /// The section the cursor is in (`env` when nothing is there).
    pub fn current_section(&self) -> Section {
        if let Some((s, _, _)) = &self.only {
            return *s;
        }
        self.current_row().map_or(Section::Env, GridRow::section)
    }

    fn var(&self, s: Section, i: usize) -> Option<&EnvVar> {
        self.work.vars(s).get(i)
    }

    fn current_var(&self) -> Option<(Section, EnvVar)> {
        match self.current_row()? {
            GridRow::Var(s, i) => self.var(s, i).map(|v| (s, v.clone())),
            GridRow::Header(_) => None,
        }
    }

    /// A placeholder hides nothing (it has no value): its edit form
    /// starts empty and an empty submit is an edit, not "kept".
    fn hidden(&self, s: Section, v: &EnvVar) -> bool {
        v.secret && !v.placeholder && !self.revealed.contains(&(s, v.key.clone()))
    }

    /// The selected vars: every var row in the `V` range, else the
    /// cursor's var.
    pub fn selected_vars(&self) -> Vec<(Section, EnvVar)> {
        let rows = self.rows();
        let range = match self.anchor {
            Some(a) => a.min(self.cursor)..=a.max(self.cursor),
            None => self.cursor..=self.cursor,
        };
        range
            .filter_map(|i| match rows.get(i) {
                Some(GridRow::Var(s, j)) => self.var(*s, *j).map(|v| (*s, v.clone())),
                _ => None,
            })
            .collect()
    }

    /// Put the cursor on `key` in `s` (unfolding it).
    pub fn select(&mut self, s: Section, key: &str) {
        self.folded.remove(&s);
        let Some(i) = self.work.vars(s).iter().position(|v| v.key == key) else {
            return;
        };
        if let Some(pos) = self.rows().iter().position(|r| *r == GridRow::Var(s, i)) {
            self.cursor = pos;
        }
    }

    /// Drop the `V` range.
    pub fn clear_anchor(&mut self) {
        self.anchor = None;
    }

    // -- keys ---------------------------------------------------------------

    /// A key. Popups first; then the grid's own keys.
    pub fn handle_key(&mut self, key: KeyEvent, clip: &mut dyn Clip) -> GridOutcome {
        if let Some(p) = self.popup.take() {
            return self.popup_key(p, key);
        }
        if std::mem::take(&mut self.z_pending) {
            let s = self.current_section();
            match key.code {
                KeyCode::Char('c') => self.fold(s, Some(true)),
                KeyCode::Char('o') => self.fold(s, Some(false)),
                KeyCode::Char('a') => self.fold(s, None),
                _ => {}
            }
            return GridOutcome::Handled;
        }
        let n = self.rows().len();
        let mv = |g: &mut Self, d: isize| {
            if n > 0 {
                g.cursor = (g.cursor as isize + d).clamp(0, n as isize - 1) as usize;
            }
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => mv(self, 1),
            KeyCode::Char('k') | KeyCode::Up => mv(self, -1),
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => mv(self, n as isize),
            KeyCode::PageDown => mv(self, 10),
            KeyCode::PageUp => mv(self, -10),
            KeyCode::Esc if self.anchor.is_some() => self.anchor = None,
            KeyCode::Char('z') => self.z_pending = true,
            KeyCode::Char('V') => {
                self.anchor = match self.anchor {
                    Some(_) => None,
                    None => Some(self.cursor),
                }
            }
            KeyCode::Enter => self.start_edit(),
            KeyCode::Char('a') => self.start_add(),
            KeyCode::Char('d') => self.start_delete(),
            KeyCode::Char('y') => self.yank(clip),
            KeyCode::Char('p') => self.paste(clip),
            KeyCode::Char('S') => self.toggle_secret(),
            KeyCode::Char('v') => self.toggle_reveal(),
            KeyCode::Char('I' | 'E' | 'n' | 'C' | 'D') if self.only.is_some() => {
                return GridOutcome::Ignored;
            }
            KeyCode::Char('I') => {
                let f = Form::new(format!("import a .env file into {}", self.name), "import")
                    .field("path", "")
                    .field("part", Section::Env.label());
                self.popup = Some(Popup::Form(FormKind::Import { auto_part: true }, f));
            }
            KeyCode::Char('E') => {
                let f = Form::new(format!("export {} to a .env file", self.name), "export")
                    .field("path", &format!("{}.env", self.name))
                    .field("part", "env");
                self.popup = Some(Popup::Form(FormKind::Export, f));
            }
            KeyCode::Char('n') => {
                let f = Form::new("new profile", "create").field("name", "");
                self.popup = Some(Popup::Form(FormKind::New, f));
            }
            KeyCode::Char('C') => {
                let f = Form::new(format!("clone {} as", self.name), "clone")
                    .field("name", &format!("{}-copy", self.name));
                self.popup = Some(Popup::Form(FormKind::Clone, f));
            }
            KeyCode::Char('D') => {
                self.popup = Some(Popup::Confirm(
                    ConfirmKind::DeleteProfile,
                    format!("delete profile `{}` (history keeps it)?", self.name),
                ));
            }
            _ => return GridOutcome::Ignored,
        }
        GridOutcome::Handled
    }

    /// A paste while a form is open goes into it; otherwise `false`.
    pub fn handle_paste(&mut self, text: &str) -> bool {
        match &mut self.popup {
            Some(Popup::Form(_, f)) => f.paste(text),
            // A confirm takes y / anything else, not text.
            Some(_) => {}
            None => self.paste_on_grid(text),
        }
        true
    }

    /// A terminal paste on the grid itself (no value being edited).
    /// Multi-line `KEY=value` text merges like `p`; a single `KEY=value`
    /// line adds that pair. Anything else is refused rather than
    /// overwriting the value under the cursor: a stray paste must not
    /// clobber a var (Enter, then paste, sets one value).
    fn paste_on_grid(&mut self, text: &str) {
        let body = text.trim_matches(['\n', '\r']);
        if body.trim().is_empty() {
            return;
        }
        if body.lines().count() > 1 {
            return self.paste_text(body);
        }
        let parsed = parse_sections(body, self.current_section());
        let pairs: usize = Section::ALL.iter().map(|s| parsed.pairs(*s).len()).sum();
        if parsed.errors.is_empty() && pairs == 1 {
            return self.merge_parsed(&parsed);
        }
        self.error("paste: not KEY=value | Enter edits the value, then paste");
    }

    fn fold(&mut self, s: Section, how: Option<bool>) {
        let close = how.unwrap_or(!self.folded.contains(&s));
        if close {
            self.folded.insert(s);
        } else {
            self.folded.remove(&s);
        }
        self.anchor = None;
        if let Some(pos) = self.rows().iter().position(|r| *r == GridRow::Header(s)) {
            self.cursor = pos;
        }
    }

    fn start_add(&mut self) {
        let s = self.current_section();
        let f = Form::new(format!("add var under [{}]", self.label_of(s)), "add")
            .field("key", "")
            .field("value", "")
            .mask_when(0, 1, is_secret_key);
        self.popup = Some(Popup::Form(FormKind::Add(s), f));
    }

    fn start_edit(&mut self) {
        match self.current_row() {
            Some(GridRow::Header(s)) => return self.fold(s, None),
            None => return,
            _ => {}
        }
        let Some((s, v)) = self.current_var() else {
            return;
        };
        let hidden = self.hidden(s, &v);
        if !hidden && v.value.contains('\n') {
            self.error(format!("{} has a multi-line value | R edits it raw", v.key));
            return;
        }
        let f = if hidden {
            Form::new(
                format!(
                    "new value for {} [{}] (secret, hidden)",
                    v.key,
                    self.label_of(s)
                ),
                "set (empty keeps it)",
            )
            .masked_field("value", "")
        } else {
            Form::new(format!("edit {} [{}]", v.key, self.label_of(s)), "set")
                .field("value", &v.value)
        };
        self.popup = Some(Popup::Form(
            FormKind::Edit {
                section: s,
                key: v.key,
                hidden,
            },
            f,
        ));
    }

    fn start_delete(&mut self) {
        let sel = self.selected_vars();
        if sel.is_empty() {
            self.error("d: put the cursor on a var (or V a range)");
            return;
        }
        let keys: Vec<String> = sel.iter().map(|(_, v)| v.key.clone()).collect();
        let msg = if keys.len() == 1 {
            format!("delete `{}` from [{}]?", keys[0], self.label_of(sel[0].0))
        } else {
            format!(
                "delete {} ({})?",
                plural(keys.len(), "var"),
                key_list(&keys)
            )
        };
        let which = sel.into_iter().map(|(s, v)| (s, v.key)).collect();
        self.popup = Some(Popup::Confirm(ConfirmKind::Delete(which), msg));
    }

    fn yank(&mut self, clip: &mut dyn Clip) {
        let sel = self.selected_vars();
        if sel.is_empty() {
            return;
        }
        let ranged = self.anchor.is_some();
        let (text, what) = if ranged {
            let http: Vec<EnvVar> = sel
                .iter()
                .filter(|(s, _)| *s == Section::Http)
                .map(|(_, v)| v.clone())
                .collect();
            let env: Vec<EnvVar> = sel
                .iter()
                .filter(|(s, _)| *s == Section::Env)
                .map(|(_, v)| v.clone())
                .collect();
            let text = if http.is_empty() {
                to_dotenv(&env)
            } else if env.is_empty() {
                to_dotenv(&http)
            } else {
                to_sectioned_dotenv(&http, &env)
            };
            (text, format!("{} as .env lines", plural(sel.len(), "var")))
        } else {
            let (s, v) = &sel[0];
            (
                v.value.clone(),
                format!("the value of {} [{}]", v.key, self.label_of(*s)),
            )
        };
        match clip.set(&text) {
            Ok(()) => {
                self.anchor = None;
                self.info(format!("yanked {what}"));
            }
            Err(e) => self.error(format!("clipboard: {e}")),
        }
    }

    fn paste(&mut self, clip: &mut dyn Clip) {
        match clip.get() {
            Ok(t) => self.paste_text(&t),
            Err(e) => self.error(format!("clipboard: {e}")),
        }
    }

    /// `p`'s work on `text`: one line sets the value under the cursor;
    /// `.env` lines merge into the sections (added / replaced counts).
    fn paste_text(&mut self, text: &str) {
        let text = crate::paste::paste_text(text);
        let body = text.trim_end_matches(['\n', '\r']);
        if body.lines().count() <= 1 {
            let Some((s, v)) = self.current_var() else {
                return self.error("p: no var to paste into | a adds one");
            };
            self.work.set(s, &v.key, body);
            return self.info(format!("pasted into {} | w to save", v.key));
        }
        let parsed = parse_sections(body, self.current_section());
        if !parsed.errors.is_empty() {
            return self.error(format!("not pasted: {}", parsed.error_summary()));
        }
        self.merge_parsed(&parsed);
    }

    fn merge_parsed(&mut self, parsed: &SectionedDotenv) {
        let (mut added, mut replaced) = (0, 0);
        for s in Section::ALL {
            let into = self.only.as_ref().map_or(s, |(o, _, _)| *o);
            let c = self.work.merge_pairs(into, parsed.pairs(s));
            added += c.added;
            replaced += c.replaced;
        }
        self.clamp();
        self.info(format!("added {added}, replaced {replaced} | w to save"));
    }

    fn toggle_secret(&mut self) {
        let sel = self.selected_vars();
        if sel.is_empty() {
            return;
        }
        let on = sel.iter().any(|(_, v)| !v.secret);
        for (s, v) in &sel {
            if let Some(m) = self.work.vars_mut(*s).iter_mut().find(|m| m.key == v.key) {
                m.secret = on;
            }
        }
        self.anchor = None;
        let what = if on { "secret" } else { "not secret" };
        self.info(format!(
            "{} marked {what} | w to save",
            plural(sel.len(), "var")
        ));
    }

    fn toggle_reveal(&mut self) {
        let secrets: Vec<(Section, String)> = self
            .selected_vars()
            .into_iter()
            .filter(|(_, v)| v.secret)
            .map(|(s, v)| (s, v.key))
            .collect();
        self.anchor = None;
        if secrets.is_empty() {
            return self.info("v: nothing secret here");
        }
        let reveal = secrets.iter().any(|k| !self.revealed.contains(k));
        for k in &secrets {
            if reveal {
                self.revealed.insert(k.clone());
            } else {
                self.revealed.remove(k);
            }
        }
        let keys: Vec<String> = secrets.into_iter().map(|(_, k)| k).collect();
        self.info(format!(
            "{} {}",
            if reveal { "revealed" } else { "hid" },
            key_list(&keys)
        ));
    }

    fn popup_key(&mut self, p: Popup, key: KeyEvent) -> GridOutcome {
        match p {
            Popup::Confirm(kind, _) => {
                if key.code != KeyCode::Char('y') {
                    self.info("cancelled");
                    return GridOutcome::Handled;
                }
                self.confirm(kind)
            }
            Popup::Form(kind, mut f) => {
                let before_path = f.value(0).to_string();
                let before_part = f.value(1).to_string();
                match f.handle_key(&key) {
                    FormOutcome::Cancel => {
                        if let FormKind::Edit {
                            hidden: true, key, ..
                        } = &kind
                        {
                            self.info(format!("{key} kept"));
                        } else {
                            self.info("cancelled");
                        }
                        GridOutcome::Handled
                    }
                    FormOutcome::Continue => {
                        let kind = match kind {
                            FormKind::Import { mut auto_part } => {
                                if f.value(1) != before_part {
                                    auto_part = false;
                                }
                                if auto_part && f.value(0) != before_path {
                                    let part = import_part_for(f.value(0));
                                    f.set_value(1, part.label());
                                }
                                FormKind::Import { auto_part }
                            }
                            k => k,
                        };
                        self.popup = Some(Popup::Form(kind, f));
                        GridOutcome::Handled
                    }
                    FormOutcome::Submit => self.submit(kind, f),
                }
            }
        }
    }

    /// Submit a form; a refused input keeps it open with the reason.
    fn submit(&mut self, kind: FormKind, f: Form) -> GridOutcome {
        let keep = |g: &mut Self, kind: FormKind, f: Form, why: String| {
            g.error(why);
            g.popup = Some(Popup::Form(kind, f));
            GridOutcome::Handled
        };
        match kind {
            FormKind::Add(s) => {
                let k = f.value(0).trim().to_string();
                if k.is_empty() {
                    return keep(self, FormKind::Add(s), f, "a key first".into());
                }
                if !is_valid_key(&k) {
                    let why = format!("bad key `{k}` (a letter or _, then letters, digits, _ . -)");
                    return keep(self, FormKind::Add(s), f, why);
                }
                if self.work.get(s, &k).is_some() {
                    let why = format!(
                        "{k} exists in [{}] | Esc, then Enter edits it",
                        self.label_of(s)
                    );
                    return keep(self, FormKind::Add(s), f, why);
                }
                let value = f.value(1).to_string();
                self.work.set(s, &k, &value);
                self.anchor = None;
                self.select(s, &k);
                let secret = self.work.get(s, &k).is_some_and(|v| v.secret);
                self.info(format!(
                    "added {k} to [{}]{} | w to save",
                    self.label_of(s),
                    if secret { " (secret)" } else { "" }
                ));
                GridOutcome::Handled
            }
            FormKind::Edit {
                section,
                key,
                hidden,
            } => {
                let value = f.value(0).to_string();
                if hidden && value.is_empty() {
                    self.info(format!("{key} kept"));
                } else {
                    self.work.set(section, &key, &value);
                    self.info(format!("{key} set | w to save"));
                }
                GridOutcome::Handled
            }
            FormKind::Import { auto_part } => {
                let path = f.value(0).trim().to_string();
                if path.is_empty() {
                    return keep(
                        self,
                        FormKind::Import { auto_part },
                        f,
                        "a path first".into(),
                    );
                }
                let Some(section) = Section::parse(f.value(1)) else {
                    let why = "part: http or env".to_string();
                    return keep(self, FormKind::Import { auto_part }, f, why);
                };
                GridOutcome::Import { path, section }
            }
            FormKind::Export => {
                let path = f.value(0).trim().to_string();
                if path.is_empty() {
                    return keep(self, FormKind::Export, f, "a path first".into());
                }
                let part = f.value(1).trim().to_ascii_lowercase();
                let (text, count) = match part.as_str() {
                    "all" | "--all" => (
                        to_sectioned_dotenv(&self.work.http, &self.work.env),
                        self.work.var_count(),
                    ),
                    other => match Section::parse(other) {
                        Some(s) => (to_dotenv(self.work.vars(s)), self.work.vars(s).len()),
                        None => {
                            let why = "part: http, env or all".to_string();
                            return keep(self, FormKind::Export, f, why);
                        }
                    },
                };
                GridOutcome::Export { path, text, count }
            }
            FormKind::New | FormKind::Clone => {
                // Names are case-insensitive: created lowercase.
                let name = kludge_profiles::normalize_profile_name(f.value(0));
                if !is_valid_profile_name(&name) {
                    let why = format!("bad profile name `{name}` (letters, digits, - _ . only)");
                    return keep(self, kind, f, why);
                }
                match kind {
                    FormKind::New => GridOutcome::NewProfile(name),
                    _ => GridOutcome::CloneProfile(name),
                }
            }
        }
    }

    fn confirm(&mut self, kind: ConfirmKind) -> GridOutcome {
        match kind {
            ConfirmKind::Delete(which) => {
                for (s, k) in &which {
                    self.work.remove(*s, k);
                }
                self.anchor = None;
                self.clamp();
                let keys: Vec<String> = which.into_iter().map(|(_, k)| k).collect();
                self.info(format!("deleted {} | w to save", key_list(&keys)));
                GridOutcome::Handled
            }
            ConfirmKind::DeleteProfile => GridOutcome::DeleteProfile,
            ConfirmKind::Import { path, parsed } => {
                let (mut added, mut replaced) = (0, 0);
                for s in Section::ALL {
                    if parsed.pairs(s).is_empty() {
                        continue;
                    }
                    let c = self.work.merge_pairs(s, parsed.pairs(s));
                    added += c.added;
                    replaced += c.replaced;
                    self.folded.remove(&s);
                }
                self.clamp();
                self.info(format!(
                    "imported {path} into {}: added {added}, replaced {replaced} | w to save",
                    parts_label(&parsed)
                ));
                GridOutcome::Handled
            }
        }
    }

    /// The host read and parsed an import file (without errors): ask,
    /// with counts, before merging each part's pairs into that part.
    pub fn offer_import(&mut self, path: String, parsed: SectionedDotenv) {
        if parsed.is_empty() {
            return self.info(format!("{path}: no KEY=value lines"));
        }
        let mut probe = self.work.clone();
        let (mut added, mut replaced, mut unchanged) = (0, 0, 0);
        for s in Section::ALL {
            let c = probe.merge_pairs(s, parsed.pairs(s));
            added += c.added;
            replaced += c.replaced;
            unchanged += c.unchanged;
        }
        let msg = format!(
            "import {} into {} {}: added {added}, replaced {replaced}, unchanged {unchanged} (from {path})?",
            plural(parsed.len(), "var"),
            self.name,
            parts_label(&parsed),
        );
        self.popup = Some(Popup::Confirm(ConfirmKind::Import { path, parsed }, msg));
    }

    // -- raw text -------------------------------------------------------------

    /// Both parts as raw `.env` text (`# [http]` / `# [env]` markers),
    /// masked as this view shows them, plus the masked keys.
    pub fn raw_text(&self) -> (String, HashSet<(Section, String)>) {
        self.work.masked_dotenv(&self.revealed)
    }

    /// Apply an edited raw text to the working copy: every line must
    /// parse (a bad one is reported by number and nothing changes); a
    /// still-masked secret keeps its stored value; lines before any
    /// marker go to `env`. Returns the counts note.
    pub fn apply_raw(
        &mut self,
        text: &str,
        masked: &HashSet<(Section, String)>,
    ) -> Result<String, String> {
        let parsed = parse_sections(text, Section::Env);
        if !parsed.errors.is_empty() {
            return Err(format!("not saved: {}", parsed.error_summary()));
        }
        let c = self.work.replace_from_sections(&parsed, masked);
        self.clamp();
        Ok(format!(
            "added {}, changed {}, unchanged {}, removed {}",
            c.added, c.changed, c.unchanged, c.removed
        ))
    }

    // -- drawing --------------------------------------------------------------

    /// Draw the grid (its border, title and rows) into `area`.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, view: GridView) {
        let owner = self.only.as_ref().map_or("profile", |(_, _, o)| o.as_str());
        let mut title = format!(" {owner}: {}", self.name);
        if self.dirty() {
            title.push_str(" [+]");
        }
        if view.active {
            title.push_str(" | active here");
        }
        let rows = self.rows();
        if self.anchor.is_some() {
            let sel = self.selected_vars().len();
            title.push_str(&format!(" | V {sel} selected"));
        }
        title.push(' ');
        let block = Block::default()
            .borders(Borders::ALL)
            .title(clip_to(&title, area.width.saturating_sub(2) as usize))
            .border_style(Style::default().fg(if view.focused {
                Color::Cyan
            } else {
                Color::DarkGray
            }));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let h = inner.height as usize;
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if h > 0 && self.cursor >= self.scroll + h {
            self.scroll = self.cursor + 1 - h;
        }
        let w = inner.width as usize;
        let key_w = rows
            .iter()
            .filter_map(|r| match r {
                GridRow::Var(s, i) => self.var(*s, *i).map(|v| v.key.chars().count() + 2),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .min(w * 40 / 100)
            .max(6);
        let wide = w >= 48;
        let tag_w = if wide { 16 } else { 4 };
        let range = self.anchor.map(|a| a.min(self.cursor)..=a.max(self.cursor));
        let mut lines: Vec<Line> = Vec::with_capacity(h);
        for (pos, row) in rows.iter().enumerate().skip(self.scroll).take(h) {
            let mut line = match *row {
                GridRow::Header(s) => {
                    let n = self.work.vars(s).len();
                    let folded = self.folded.contains(&s);
                    let count = match n {
                        0 => "(empty)".to_string(),
                        n => plural(n, "var"),
                    };
                    let marker = if folded { "+" } else { "-" };
                    Line::from(vec![
                        Span::styled(
                            format!("{marker} [{}]", self.label_of(s)),
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!("  {count}"), Style::default().fg(Color::DarkGray)),
                    ])
                }
                GridRow::Var(s, i) => {
                    let Some(v) = self.var(s, i) else { continue };
                    let hidden = self.hidden(s, v);
                    let key = clip_to(&format!("  {}", v.key), key_w);
                    let key_pad = key_w.saturating_sub(key.chars().count());
                    let val_w = w.saturating_sub(key_w + 2 + tag_w);
                    // A placeholder (a key created in another profile, not
                    // filled here) reads `(unset)`, dimmed: it means nothing
                    // until `Enter` gives it a value.
                    let shown = if v.placeholder {
                        PLACEHOLDER_TEXT.to_string()
                    } else if hidden {
                        MASK.to_string()
                    } else {
                        v.value.replace('\n', "\\n")
                    };
                    let val = clip_to(&shown, val_w);
                    let val_pad = val_w.saturating_sub(val.chars().count());
                    let tag = match (v.secret, hidden || v.placeholder, wide) {
                        (true, true, true) => "[secret]",
                        (true, false, true) => "[secret, shown]",
                        (true, true, false) => "[s]",
                        (true, false, false) => "[s+]",
                        _ => "",
                    };
                    Line::from(vec![
                        Span::raw(format!("{key}{}", " ".repeat(key_pad))),
                        Span::raw("  "),
                        Span::styled(
                            format!("{val}{}", " ".repeat(val_pad)),
                            Style::default().fg(if hidden || v.placeholder {
                                Color::DarkGray
                            } else {
                                Color::Green
                            }),
                        ),
                        Span::styled(
                            format!("{tag:>w$}", w = tag_w),
                            Style::default().fg(Color::Yellow),
                        ),
                    ])
                }
            };
            if range.as_ref().is_some_and(|r| r.contains(&pos)) {
                line = line.style(Style::default().bg(Color::DarkGray));
            }
            if pos == self.cursor && view.focused {
                line = line.style(Style::default().add_modifier(Modifier::REVERSED));
            }
            lines.push(line);
        }
        if self.work.var_count() == 0 && lines.len() + 2 < h && self.only.is_some() {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "a add, p paste KEY=value lines",
                Style::default().fg(Color::DarkGray),
            ));
        } else if self.work.var_count() == 0 && lines.len() + 2 < h {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "a add, p paste .env lines, I import a .env file",
                Style::default().fg(Color::DarkGray),
            ));
            lines.push(Line::styled(
                "[http]: {{KEY}} in HTTP. [env]: what this session spawns.",
                Style::default().fg(Color::DarkGray),
            ));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }

    /// Draw the open popup (if any) centred in `area`.
    pub fn render_popup(&self, frame: &mut Frame, area: Rect) {
        match &self.popup {
            None => {}
            Some(Popup::Form(_, f)) => f.render(frame, area),
            Some(Popup::Confirm(_, msg)) => render_confirm(frame, area, msg),
        }
    }
}

/// `[http]`, `[env]` or `[http] + [env]`: the parts `parsed` fills.
fn parts_label(parsed: &SectionedDotenv) -> String {
    let parts: Vec<String> = Section::ALL
        .iter()
        .filter(|s| !parsed.pairs(**s).is_empty())
        .map(|s| format!("[{}]", s.label()))
        .collect();
    parts.join(" + ")
}

/// `http` when the file name (not the directory) mentions it, else `env`.
pub fn import_part_for(path: &str) -> Section {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name.to_ascii_lowercase().contains("http") {
        Section::Http
    } else {
        Section::Env
    }
}

/// A `y`-to-confirm popup that grows to fit (wrapped) `msg`.
pub fn render_confirm(frame: &mut Frame, area: Rect, msg: &str) {
    let w = (area.width * 7 / 10).clamp(52, 76).min(area.width);
    let inner_w = w.saturating_sub(2).max(1) as usize;
    // Word wrap loses some of each line: allow a fifth more.
    let extra = (msg.chars().count() * 6 / 5)
        .div_ceil(inner_w)
        .saturating_sub(1) as u16;
    let h = (4 + extra).min(area.height);
    let r = Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    };
    crate::overlay::clear(frame, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" confirm ")
        .border_style(Style::default().fg(Color::LightRed));
    let inner = block.inner(r);
    frame.render_widget(block, r);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(msg.to_string()),
            Line::styled(
                "y confirms, any other key cancels",
                Style::default().fg(Color::DarkGray),
            ),
        ])
        .wrap(Wrap { trim: false }),
        inner,
    );
}

#[cfg(test)]
mod tests {
    /// The shared rows come first, the host's after them, and the grid's
    /// keys are each written once.
    #[test]
    fn the_grid_keys_macro_puts_the_host_rows_last() {
        const T: &[crate::HereKey] = crate::profile_grid_keys![("w", "save", "Save")];
        assert_eq!(T[0].0, "j / k  g / G");
        assert_eq!(T.last(), Some(&("w", "save", "Save")));
        let mut keys: Vec<&str> = T.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};

    /// The glyph guard's rule: ASCII plus box drawing (the borders).
    fn glyphs_ok(s: &str) -> bool {
        s.chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c))
    }

    #[derive(Default)]
    struct MemClip(String);
    impl Clip for MemClip {
        fn get(&mut self) -> Result<String, String> {
            Ok(self.0.clone())
        }
        fn set(&mut self, t: &str) -> Result<(), String> {
            self.0 = t.to_string();
            Ok(())
        }
    }

    fn k(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }
    fn keys(g: &mut ProfileGrid, clip: &mut MemClip, s: &str) -> GridOutcome {
        let mut last = GridOutcome::Handled;
        for c in s.chars() {
            last = g.handle_key(k(c), clip);
        }
        last
    }

    fn sample() -> ProfileGrid {
        let mut p = EnvProfile::new("dev");
        p.set(Section::Http, "BASE_URL", "http://dev");
        p.set(Section::Http, "API_TOKEN", "t0k-secret");
        p.set(Section::Env, "RUST_LOG", "debug");
        ProfileGrid::new(p)
    }

    fn draw(g: &mut ProfileGrid, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| {
            let a = f.area();
            g.render(
                f,
                a,
                GridView {
                    focused: true,
                    active: true,
                },
            );
            g.render_popup(f, a);
        })
        .unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `single`: one section under its own label, the profile-level keys
    /// left to the host, a multi-line paste into that section.
    #[test]
    fn a_single_section_grid_is_one_part_with_its_own_label() {
        let mut p = EnvProfile::new("api");
        p.set(Section::Http, "HOST", "x");
        let mut g = ProfileGrid::single(p, Section::Http, "collection", "vars");
        assert_eq!(
            g.rows(),
            [
                GridRow::Header(Section::Http),
                GridRow::Var(Section::Http, 0)
            ]
        );
        let text = draw(&mut g, 70, 8);
        assert!(
            text.contains("collection: api") && text.contains("- [vars]  1 var"),
            "{text}"
        );
        assert!(!text.contains("[env]"));
        let mut clip = MemClip::default();
        for c in ['I', 'E', 'n', 'C', 'D'] {
            assert_eq!(g.handle_key(k(c), &mut clip), GridOutcome::Ignored, "{c}");
        }
        keys(&mut g, &mut clip, "a");
        assert!(draw(&mut g, 80, 12).contains("add var under [vars]"));
        g.handle_key(code(KeyCode::Esc), &mut clip);
        clip.0 = "# [env]\nA=1\nB=2\n".into();
        keys(&mut g, &mut clip, "p");
        assert_eq!(g.work.http.len(), 3, "markers or not, into the one part");
        assert!(g.work.env.is_empty());
    }

    #[test]
    fn rows_are_two_foldable_sections_and_secrets_are_masked() {
        let mut g = sample();
        assert_eq!(
            g.rows(),
            [
                GridRow::Header(Section::Http),
                GridRow::Var(Section::Http, 0),
                GridRow::Var(Section::Http, 1),
                GridRow::Header(Section::Env),
                GridRow::Var(Section::Env, 0),
            ]
        );
        let text = draw(&mut g, 70, 10);
        assert!(glyphs_ok(&text), "{text}");
        assert!(text.contains("- [http]  2 vars") && text.contains("- [env]  1 var"));
        assert!(
            text.contains(MASK) && !text.contains("t0k-secret"),
            "{text}"
        );
        let mut clip = MemClip::default();
        keys(&mut g, &mut clip, "zc");
        assert_eq!(g.rows().len(), 3, "http folded");
        assert!(draw(&mut g, 70, 10).contains("+ [http]"));
        keys(&mut g, &mut clip, "zo");
        assert_eq!(g.rows().len(), 5);
    }

    /// `a` under the cursor's section: the form shows which, typing / Tab
    /// / Enter produce the row; Esc leaves the profile unchanged.
    #[test]
    fn a_adds_under_the_cursor_section_through_the_compact_form() {
        let mut g = sample();
        let mut clip = MemClip::default();
        keys(&mut g, &mut clip, "G"); // RUST_LOG in [env]
        keys(&mut g, &mut clip, "a");
        let text = draw(&mut g, 80, 20);
        assert!(text.contains("add var under [env]"), "{text}");
        keys(&mut g, &mut clip, "PORT");
        g.handle_key(code(KeyCode::Tab), &mut clip);
        keys(&mut g, &mut clip, "8080");
        assert_eq!(
            g.handle_key(code(KeyCode::Enter), &mut clip),
            GridOutcome::Handled
        );
        assert!(!g.has_popup());
        assert_eq!(g.work.get(Section::Env, "PORT").unwrap().value, "8080");
        assert!(g.dirty());
        assert_eq!(g.current_row(), Some(GridRow::Var(Section::Env, 1)));

        // Esc cancels: nothing changes.
        let before = g.work.clone();
        keys(&mut g, &mut clip, "gaX");
        g.handle_key(code(KeyCode::Esc), &mut clip);
        assert_eq!(g.work, before);
        assert!(!g.has_popup());

        // A secret-looking key's value is typed as *s.
        keys(&mut g, &mut clip, "a");
        keys(&mut g, &mut clip, "DB_PASSWORD");
        g.handle_key(code(KeyCode::Tab), &mut clip);
        keys(&mut g, &mut clip, "hunter2");
        let text = draw(&mut g, 80, 20);
        assert!(
            !text.contains("hunter2") && text.contains("add var under [http]"),
            "{text}"
        );
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert!(g.work.get(Section::Http, "DB_PASSWORD").unwrap().secret);
        // An existing key keeps the form open with the reason.
        keys(&mut g, &mut clip, "a");
        keys(&mut g, &mut clip, "BASE_URL");
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert!(g.has_popup());
        assert!(g.take_note().unwrap().1);
    }

    #[test]
    fn edit_yank_paste_range_and_reveal() {
        let mut g = sample();
        let mut clip = MemClip::default();
        // Hidden secret: empty edit keeps it.
        keys(&mut g, &mut clip, "jj");
        assert_eq!(g.current_var().unwrap().1.key, "API_TOKEN");
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert!(!draw(&mut g, 80, 20).contains("t0k-secret"));
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert_eq!(
            g.work.get(Section::Http, "API_TOKEN").unwrap().value,
            "t0k-secret"
        );
        // y copies the real value; v reveals.
        keys(&mut g, &mut clip, "y");
        assert_eq!(clip.0, "t0k-secret");
        keys(&mut g, &mut clip, "v");
        assert!(draw(&mut g, 80, 20).contains("t0k-secret"));
        // A range across both sections yanks marked lines.
        keys(&mut g, &mut clip, "gVG");
        keys(&mut g, &mut clip, "y");
        assert!(
            clip.0.contains("# [http]\nBASE_URL=http://dev\n"),
            "{}",
            clip.0
        );
        assert!(clip.0.contains("# [env]\nRUST_LOG=debug\n"));
        // Paste .env lines into env (cursor section).
        clip.0 = "A=1\nRUST_LOG=trace\n".into();
        keys(&mut g, &mut clip, "Gp");
        assert_eq!(g.take_note().unwrap().0, "added 1, replaced 1 | w to save");
        assert_eq!(g.work.get(Section::Env, "RUST_LOG").unwrap().value, "trace");
        // S on a range; d with confirm.
        keys(&mut g, &mut clip, "GVkS");
        assert!(g.work.env.iter().all(|v| v.secret));
        keys(&mut g, &mut clip, "Gd");
        keys(&mut g, &mut clip, "y");
        assert!(g.work.get(Section::Env, "A").is_none());
    }

    #[test]
    fn a_terminal_paste_while_editing_goes_into_the_value() {
        let mut g = sample();
        let mut clip = MemClip::default();
        // BASE_URL: Enter opens the edit form with the value; the paste
        // appends its first line.
        keys(&mut g, &mut clip, "j");
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert!(g.handle_paste("/v2\nignored"));
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert_eq!(
            g.work.get(Section::Http, "BASE_URL").unwrap().value,
            "http://dev/v2"
        );
        // A hidden secret starts empty; the paste fills it, masked.
        keys(&mut g, &mut clip, "j");
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert!(g.handle_paste("new-s3cret"));
        assert!(!draw(&mut g, 80, 20).contains("new-s3cret"));
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert_eq!(
            g.work.get(Section::Http, "API_TOKEN").unwrap().value,
            "new-s3cret"
        );
        assert_eq!(clip.0, "", "a terminal paste never touches the clipboard");
    }

    #[test]
    fn a_block_paste_on_the_grid_merges_like_p_in_either_section() {
        let mut g = sample();
        let mut clip = MemClip::default();
        // Cursor on [http]: the pairs land under http.
        assert!(g.handle_paste("BASE_URL=http://prod\r\nNEW_KEY=1\n"));
        assert_eq!(g.take_note().unwrap().0, "added 1, replaced 1 | w to save");
        assert_eq!(g.work.get(Section::Http, "NEW_KEY").unwrap().value, "1");
        assert_eq!(
            g.work.get(Section::Http, "BASE_URL").unwrap().value,
            "http://prod"
        );
        // Cursor in [env]: they land under env.
        keys(&mut g, &mut clip, "G");
        assert!(g.handle_paste("RUST_LOG=trace\nOTHER=x"));
        assert_eq!(g.take_note().unwrap().0, "added 1, replaced 1 | w to save");
        assert_eq!(g.work.get(Section::Env, "RUST_LOG").unwrap().value, "trace");
        assert!(g.work.get(Section::Http, "OTHER").is_none());
        // One KEY=value line adds that pair.
        assert!(g.handle_paste("ONE=1\n"));
        assert_eq!(g.work.get(Section::Env, "ONE").unwrap().value, "1");
        // Plain text on the grid is refused, never written over a value.
        let before = g.work.clone();
        assert!(g.handle_paste("just some text"));
        assert!(g.take_note().unwrap().1, "an error note");
        assert!(g.work.same_vars(&before));
    }

    #[test]
    fn import_and_export_hand_paths_to_the_host() {
        let mut g = sample();
        let mut clip = MemClip::default();
        keys(&mut g, &mut clip, "I");
        keys(&mut g, &mut clip, "local.env");
        assert_eq!(
            g.handle_key(code(KeyCode::Enter), &mut clip),
            GridOutcome::Import {
                path: "local.env".into(),
                section: Section::Env
            },
            "env by default"
        );
        keys(&mut g, &mut clip, "I");
        keys(&mut g, &mut clip, "dev.http.env");
        assert_eq!(
            g.handle_key(code(KeyCode::Enter), &mut clip),
            GridOutcome::Import {
                path: "dev.http.env".into(),
                section: Section::Http
            },
            "http in the file name picks http"
        );
        g.offer_import("x.env".into(), parse_sections("NEW=1\n", Section::Env));
        assert!(draw(&mut g, 80, 20).contains("added 1"));
        keys(&mut g, &mut clip, "y");
        assert_eq!(g.work.get(Section::Env, "NEW").unwrap().value, "1");

        keys(&mut g, &mut clip, "E");
        g.handle_key(code(KeyCode::Tab), &mut clip);
        for _ in 0..3 {
            g.handle_key(code(KeyCode::Backspace), &mut clip);
        }
        keys(&mut g, &mut clip, "all");
        match g.handle_key(code(KeyCode::Enter), &mut clip) {
            GridOutcome::Export { path, text, count } => {
                assert_eq!(path, "dev.env");
                assert_eq!(count, 4);
                assert!(text.contains("# [http]") && text.contains("API_TOKEN=t0k-secret"));
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn raw_round_trip_with_both_sections() {
        let mut g = sample();
        let (text, masked) = g.raw_text();
        assert!(!text.contains("t0k-secret"));
        let edited = text.replace("RUST_LOG=debug", "RUST_LOG=info\nNEW=1");
        let note = g.apply_raw(&edited, &masked).unwrap();
        assert_eq!(note, "added 1, changed 1, unchanged 2, removed 0");
        assert_eq!(
            g.work.get(Section::Http, "API_TOKEN").unwrap().value,
            "t0k-secret"
        );
        assert_eq!(g.work.get(Section::Env, "NEW").unwrap().value, "1");
        let err = g
            .apply_raw("# [env]\nOK=1\nNOEQUALS\n", &masked)
            .unwrap_err();
        assert!(err.contains("line 3"), "{err}");
    }

    #[test]
    fn profile_forms_validate_names() {
        let mut g = sample();
        let mut clip = MemClip::default();
        keys(&mut g, &mut clip, "n");
        keys(&mut g, &mut clip, "bad name");
        g.handle_key(code(KeyCode::Enter), &mut clip);
        assert!(g.has_popup(), "a bad name keeps the form");
        for _ in 0..8 {
            g.handle_key(code(KeyCode::Backspace), &mut clip);
        }
        keys(&mut g, &mut clip, "stage");
        assert_eq!(
            g.handle_key(code(KeyCode::Enter), &mut clip),
            GridOutcome::NewProfile("stage".into())
        );
        keys(&mut g, &mut clip, "C");
        assert_eq!(
            g.handle_key(code(KeyCode::Enter), &mut clip),
            GridOutcome::CloneProfile("dev-copy".into())
        );
        keys(&mut g, &mut clip, "D");
        assert_eq!(keys(&mut g, &mut clip, "y"), GridOutcome::DeleteProfile);
        assert_eq!(keys(&mut g, &mut clip, "w"), GridOutcome::Ignored);
    }
}
