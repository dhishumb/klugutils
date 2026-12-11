//! `a` in Projects: pick a repo by walking the filesystem instead of
//! typing a path. Each directory shows what issei sees in it (`git`,
//! `node`, `py`, `rust`, `locust`) and whether it is in the store
//! already; `s` lists every repo under the current directory; Enter
//! onboards the selected one (the Projects view runs the scan and
//! shows the review). The directory you leave from is remembered.

use crate::tui::keys::{Key, TYPE, Table, k, quiet};
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Padding, Paragraph},
};

use crate::{
    detect::browse::{self, Entry},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{FilePickId, Msg, PromptId},
        overlay,
        theme::Theme,
        widgets::{Help, plain},
        workspace::Shared,
    },
};

/// Dir mode lists one directory; repos mode lists every repo under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModeKind {
    Dir,
    Repos,
}

pub struct BrowseView {
    ws: Shared,
    tx: UiSender<Msg>,
    /// Set when picking a file (files are listed, Enter on one posts
    /// `Msg::FilePicked`) rather than a repo.
    pick: Option<FilePickId>,
    dir: PathBuf,
    mode: ModeKind,
    entries: Vec<Entry>,
    cursor: usize,
    show_hidden: bool,
    filter: String,
    filtering: bool,
    scanning: bool,
    error: Option<String>,
}

impl BrowseView {
    /// Open on the remembered directory, else where issei was started,
    /// else home.
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        let remembered = ws.borrow().cfg.browse_dir.clone();
        let dir = Self::start_dir(&remembered);
        let mut v = Self {
            ws,
            tx,
            pick: None,
            dir,
            mode: ModeKind::Dir,
            entries: Vec::new(),
            cursor: 0,
            show_hidden: false,
            filter: String::new(),
            filtering: false,
            scanning: false,
            error: None,
        };
        v.read();
        v
    }

    /// Open on `dir` (tests).
    pub fn at(ws: Shared, tx: UiSender<Msg>, dir: &Path) -> Self {
        let mut v = Self::new(ws, tx);
        v.go(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
        v
    }

    /// Pick a file for `id`, starting in `dir` (hidden files shown, since
    /// `.env*` is the point). The directory is not remembered.
    pub fn pick_file(ws: Shared, tx: UiSender<Msg>, dir: &Path, id: FilePickId) -> Self {
        let mut v = Self::new(ws, tx);
        v.pick = Some(id);
        v.show_hidden = true;
        v.go(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
        v
    }

    fn start_dir(remembered: &str) -> PathBuf {
        if !remembered.is_empty() {
            let p = PathBuf::from(remembered);
            if p.is_dir() {
                return p.canonicalize().unwrap_or(p);
            }
        }
        if let Ok(cwd) = std::env::current_dir()
            && cwd.is_dir()
        {
            return cwd;
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    fn read(&mut self) {
        self.mode = ModeKind::Dir;
        self.error = None;
        let listed = if self.pick.is_some() {
            browse::list_files(&self.dir, self.show_hidden)
        } else {
            browse::list_dir(&self.dir, self.show_hidden)
        };
        match listed {
            Ok(entries) => self.entries = entries,
            Err(e) => {
                self.entries.clear();
                self.error = Some(format!("{}: {e}", self.dir.display()));
            }
        }
        self.cursor = usize::from(self.has_up());
    }

    /// Whether the listing starts with a `..` row: up a directory, or
    /// back to the listing from the repo scan. Hidden while filtering.
    fn has_up(&self) -> bool {
        self.filter.is_empty() && (self.mode == ModeKind::Repos || self.dir.parent().is_some())
    }

    /// Rows on screen: the `..` row, then the entries that pass the
    /// filter. The cursor indexes this.
    fn row_count(&self) -> usize {
        usize::from(self.has_up()) + self.visible().len()
    }

    fn go(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.filter.clear();
        self.filtering = false;
        self.read();
    }

    /// Indices into `entries` that pass the filter.
    fn visible(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| needle.is_empty() || e.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    /// The entry under the cursor; `None` on the `..` row.
    fn selected(&self) -> Option<&Entry> {
        let i = self.cursor.checked_sub(usize::from(self.has_up()))?;
        self.visible().get(i).map(|i| &self.entries[*i])
    }

    fn on_up_row(&self) -> bool {
        self.has_up() && self.cursor == 0
    }

    /// `✓ slug` when the path is a stored root, `in slug` when under one.
    fn store_state(&self, path: &Path) -> Option<(String, bool)> {
        let ws = self.ws.borrow();
        for p in &ws.projects {
            if p.root == path {
                return Some((format!("✓ {}", p.slug), true));
            }
        }
        for p in &ws.projects {
            if path.starts_with(&p.root) {
                return Some((format!("in {}", p.slug), false));
            }
        }
        None
    }

    fn remember(&self) {
        if self.pick.is_some() {
            return;
        }
        let mut ws = self.ws.borrow_mut();
        let dir = self.dir.to_string_lossy().into_owned();
        if ws.cfg.browse_dir != dir {
            ws.cfg.browse_dir = dir;
            let cfg = ws.cfg.clone();
            if let Err(e) = cfg.save(&ws.db) {
                tracing::warn!("saving browse dir: {e}");
            }
        }
    }

    /// Hand the path to the Projects view, which scans it and shows
    /// the review.
    fn onboard(&mut self, path: PathBuf) -> KeyOutcome<Msg> {
        if let Some((state, exact)) = self.store_state(&path)
            && exact
        {
            // Verdict first: a deep path would push it off the footer.
            self.error = Some(format!("already stored ({state}): {}", path.display()));
            return KeyOutcome::Consumed;
        }
        self.remember();
        self.tx.app(Msg::Prompt(
            PromptId::AddProjectPath,
            Some(path.to_string_lossy().into_owned()),
        ));
        KeyOutcome::Close
    }

    fn scan_repos(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.error = None;
        let root = self.dir.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let hits = browse::find_repos(&root);
            tx.app(Msg::Repos(root, hits));
        });
    }

    fn parent(&mut self) {
        if self.mode == ModeKind::Repos {
            self.read();
            return;
        }
        if let Some(p) = self.dir.parent() {
            let from = self.dir.clone();
            self.go(p.to_path_buf());
            // Land on the directory we came from.
            if let Some(i) = self
                .visible()
                .iter()
                .position(|i| self.entries[*i].path == from)
            {
                self.cursor = i + usize::from(self.has_up());
            }
        }
    }
}

const MOVE_ROWS: &[Key] = &[
    k("l, Right", "in", "into the folder"),
    k("h, Left, Backspace", "up", "up a folder"),
    k("/", "filter", "filter the folders as you type"),
    k("p", "path", "type a path"),
    k("-", "hidden", "show or hide hidden folders"),
    k("~", "home", "your home folder"),
    k("r", "reread", "read the folder again"),
    quiet("?", "these keys (the bar's `? keys`)"),
    k("Esc", "close", "close"),
];

const ADD_ROWS: &[Key] = &[
    k(
        "Enter",
        "add",
        "add the selected repo (or go into the folder)",
    ),
    k(".", "this dir", "add this folder"),
    k("s", "repos", "the repos under here (again: the folder)"),
];

const PICK_ROWS: &[Key] = &[k("Enter", "pick", "pick the file, or go into the folder")];

const FILTER_ROWS: &[Key] = &[
    k(
        TYPE,
        "filter",
        "filter the folders: the ones holding it are shown",
    ),
    quiet("Backspace", "delete the filter's last character"),
    k("Enter", "keep", "keep the filter"),
    k("Esc", "clear", "clear the filter"),
];

/// Browsing for a repo to add.
pub static ADD: Table = Table {
    here: "popup › browse",
    parts: &[ADD_ROWS, MOVE_ROWS],
};

/// Browsing for a file to pick.
pub static PICK: Table = Table {
    here: "popup › pick a file",
    parts: &[PICK_ROWS, MOVE_ROWS],
};

/// The browser's filter, being typed.
pub static FILTER: Table = Table {
    here: "popup › browse filter",
    parts: &[FILTER_ROWS],
};

impl View<Msg> for BrowseView {
    fn title(&self) -> &str {
        "browse"
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn keys(&self) -> &'static Table {
        if self.filtering {
            &FILTER
        } else if self.pick.is_some() {
            &PICK
        } else {
            &ADD
        }
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width * 9 / 10).clamp(40.min(area.width), 120);
        let h = (self.row_count() as u16 + 5).clamp(8.min(area.height), area.height);
        let rect = overlay::centered(area, w, h);
        overlay::clear(f, rect, theme);
        let title = match (self.pick, self.mode) {
            (Some(FilePickId::ImportEnv(env)), _) => format!(" import into {env} — pick a file "),
            (Some(FilePickId::StoreImport), _) => {
                " import into the env under the cursor — pick a file ".to_string()
            }
            (None, ModeKind::Dir) => " add project — pick a repo ".to_string(),
            (None, ModeKind::Repos) => " add project — repos under here ".to_string(),
        };
        let block = Block::bordered()
            .title(Span::styled(
                title,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let [head, list_area, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);

        let mut head_spans = vec![Span::styled(
            self.dir.display().to_string(),
            Style::default().add_modifier(Modifier::BOLD),
        )];
        if self.scanning {
            head_spans.push(Span::styled(
                "  scanning…",
                Style::default().fg(theme.muted),
            ));
        }
        if self.filtering || !self.filter.is_empty() {
            head_spans.push(Span::styled(
                format!(
                    "  /{}{}",
                    self.filter,
                    if self.filtering { "▏" } else { "" }
                ),
                Style::default().fg(theme.accent),
            ));
        }
        f.render_widget(Paragraph::new(Line::from(head_spans)), head);

        let visible = self.visible();
        let up = self.has_up().then(|| {
            let what = match self.mode {
                ModeKind::Dir => "up",
                ModeKind::Repos => "back to the directory listing",
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:<32} ", "../"), Style::default()),
                Span::styled(what, Style::default().fg(theme.muted)),
            ]))
        });
        let items: Vec<ListItem> = up
            .into_iter()
            .chain(visible.iter().map(|i| {
                let e = &self.entries[*i];
                let (state, exact) = if e.is_dir {
                    self.store_state(&e.path).unwrap_or_default()
                } else {
                    Default::default()
                };
                let name_style =
                    if e.tags.looks_like_repo() || (!e.is_dir && e.name.starts_with(".env")) {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                let shown = if e.is_dir {
                    format!("{}/", e.name)
                } else {
                    e.name.clone()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{shown:<32} "), name_style),
                    Span::styled(
                        format!("{:<20}", e.tags.labels().join(" ")),
                        Style::default().fg(theme.muted),
                    ),
                    Span::styled(
                        state,
                        Style::default().fg(if exact { theme.ok } else { theme.muted }),
                    ),
                ]))
            }))
            .collect();
        if items.is_empty() {
            let text = match (&self.error, self.mode) {
                (Some(e), _) => e.clone(),
                (None, ModeKind::Repos) => "no repos under here".to_string(),
                (None, ModeKind::Dir) if !self.filter.is_empty() => "no match".to_string(),
                (None, ModeKind::Dir) if self.pick.is_some() => "nothing here".to_string(),
                (None, ModeKind::Dir) => "no subdirectories — . adds this one".to_string(),
            };
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    text,
                    Style::default().fg(theme.muted),
                ))),
                list_area,
            );
        } else {
            let mut st = ListState::default().with_selected(Some(self.cursor.min(items.len() - 1)));
            f.render_stateful_widget(
                List::new(items).highlight_style(Style::default().bg(theme.selection)),
                list_area,
                &mut st,
            );
        }

        let foot_text = match &self.error {
            Some(e) if !self.entries.is_empty() => {
                Span::styled(e.clone(), Style::default().fg(theme.error))
            }
            _ if self.pick.is_some() => {
                Span::styled(PICK.footer(), Style::default().fg(theme.muted))
            }
            _ => {
                let this = self
                    .store_state(&self.dir)
                    .map(|(s, _)| format!("   this dir: {s}"))
                    .unwrap_or_default();
                Span::styled(
                    format!("{}{this}", ADD.footer()),
                    Style::default().fg(theme.muted),
                )
            }
        };
        f.render_widget(Paragraph::new(Line::from(foot_text)), foot);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.filtering {
            match key.code {
                KeyCode::Esc => {
                    self.filter.clear();
                    self.filtering = false;
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c)
                    if plain(&key) || key.modifiers == crossterm::event::KeyModifiers::SHIFT =>
                {
                    self.filter.push(c);
                }
                _ => {}
            }
            self.cursor = 0;
            return KeyOutcome::Consumed;
        }
        let n = self.row_count();
        match key.code {
            KeyCode::Esc => {
                self.remember();
                return KeyOutcome::Close;
            }
            KeyCode::Char('?') => {
                let here = View::<Msg>::keys(self).here;
                return KeyOutcome::Overlay(Box::new(Help::open("keys: browse", here)));
            }
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.cursor = (self.cursor + 1).min(n - 1)
            }
            KeyCode::Char('k') | KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cursor = n.saturating_sub(1),
            KeyCode::PageDown => self.cursor = (self.cursor + 10).min(n.saturating_sub(1)),
            KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(10),
            KeyCode::Char('l') | KeyCode::Right => {
                if self.on_up_row() {
                    self.parent();
                } else if let Some(e) = self.selected().filter(|e| e.is_dir) {
                    let p = e.path.clone();
                    self.go(p);
                }
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => self.parent(),
            KeyCode::Enter => {
                if self.on_up_row() {
                    self.parent();
                } else if let Some(e) = self.selected() {
                    let p = e.path.clone();
                    return match self.pick {
                        Some(id) if !e.is_dir => {
                            self.tx.app(Msg::FilePicked(id, p));
                            KeyOutcome::Close
                        }
                        Some(_) => {
                            self.go(p);
                            KeyOutcome::Consumed
                        }
                        None => self.onboard(p),
                    };
                }
            }
            KeyCode::Char('.') if self.pick.is_none() => {
                let p = self.dir.clone();
                return self.onboard(p);
            }
            KeyCode::Char('s') if self.pick.is_none() => match self.mode {
                ModeKind::Dir => self.scan_repos(),
                ModeKind::Repos => self.read(),
            },
            KeyCode::Char('r') => self.read(),
            KeyCode::Char('-') => {
                self.show_hidden = !self.show_hidden;
                self.read();
            }
            KeyCode::Char('~') => {
                if let Some(h) = std::env::var_os("HOME") {
                    self.go(PathBuf::from(h));
                }
            }
            KeyCode::Char('/') => {
                self.filtering = true;
                self.cursor = 0;
            }
            KeyCode::Char('p') => {
                // Hand over to the owner's prompt so this overlay is
                // not left under what follows.
                self.remember();
                let seed = format!("{}/", self.dir.display());
                self.tx.app(match self.pick {
                    Some(id) => Msg::AskFile(id, seed),
                    None => Msg::AskPath(seed),
                });
                return KeyOutcome::Close;
            }
            _ => {}
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Repos(root, hits) if *root == self.dir => {
                self.scanning = false;
                self.mode = ModeKind::Repos;
                self.entries = hits.clone();
                self.cursor = 1;
                self.error = None;
                true
            }
            Msg::Repos(..) => {
                self.scanning = false;
                true
            }
            _ => false,
        }
    }
}
