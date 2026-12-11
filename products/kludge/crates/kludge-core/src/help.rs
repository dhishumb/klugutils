//! The `?` keybinding modal.
//!
//! kludge has enough bindings that a hint bar along the bottom stopped
//! being a reference and started being wallpaper. This replaces it with
//! a searchable modal, shaped after plyterm's: a category sidebar with
//! per-category hit counts on the left, rows on the right, and a prompt
//! on the bottom line.
//!
//! The first category is **Here**: the keys of the pane / state the user
//! was in when they pressed `?` (`Tab::help_here`, the same table as
//! `Tab::hint_row`), selected on open — "which key, from here?" answered
//! before anything else.
//!
//! Two modes, switched by the user rather than by the query, so vim
//! keys navigate instead of typing themselves into the filter:
//!
//! - **Browse** (default) — `j`/`k` move, `h`/`l` switch category, `/`
//!   opens the prompt, `q` closes. The sidebar picks a category; the
//!   body lists that category's bindings in definition order.
//! - **Search** — every keystroke is query text. Every binding in every
//!   category is fuzzy-ranked (nucleo, fzf-style) with the matched
//!   character positions kept so they can be highlighted. The sidebar
//!   becomes a histogram of where the hits landed.
//!
//! `Enter` leaves Search but *keeps* the query, so the hit list stays up
//! and `j`/`k` walk it. That's why the row list keys on
//! `query.is_empty()` and the key handler keys on the mode — they answer
//! different questions ("what is shown" vs "what does a letter mean").
//!
//! On top of fuzzy there's a **semantic** pass: binding text is
//! embedded through the shared [`EmbeddingClient`], the query is
//! embedded, and the nearest bindings that fuzzy *missed* are appended
//! under a "related" heading. That's what makes "close the window"
//! find `:q` when no substring matches. It's entirely best-effort —
//! the embedding backend may be unreachable or disabled, in which case
//! the modal is exactly the fuzzy one. With the bundled backend it only
//! runs while the model is already resident
//! ([`EmbeddingClient::is_resident`]): opening help never loads it.

use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_agents::embeddings::EmbeddingClient;
use kludge_tab_api::HelpSection;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

/// Minimum query length before the semantic pass is worth running.
/// Below this, fuzzy is both faster and more precise.
const SEMANTIC_MIN_QUERY: usize = 3;

/// How many semantic suggestions to append.
const SEMANTIC_LIMIT: usize = 6;

/// Width of the cursor-marker gutter (`" ▌"` / `"  "`).
const MARKER_W: usize = 2;

/// Blank columns between the key column and the description column.
const KEY_GAP: usize = 2;

/// The key column never shrinks below this, so short-key categories
/// still line their descriptions up at a readable column.
const KEY_COL_MIN: usize = 8;

/// ...and never grows past this, so one `<leader> o · <leader> d p`
/// can't push every description off the right edge.
const KEY_COL_MAX: usize = 24;

/// How many lines the detail line (the selected row's whole text) may
/// wrap to. Every row itself is one line, cut with `...`.
const DETAIL_LINES: usize = 3;

/// Columns a row's description keeps before its search tag is dropped.
const MIN_DESC: usize = 12;

/// One keybinding, flattened out of its [`HelpSection`].
#[derive(Clone)]
pub struct Entry {
    pub key: String,
    pub desc: String,
    /// Index into [`HelpState::categories`].
    pub category: usize,
}

impl Entry {
    /// The text fuzzy and semantic search both match against.
    fn haystack(&self) -> String {
        format!("{}  {}", self.key, self.desc)
    }
}

/// Result of the semantic pass, filled in on a worker.
///
/// Held by `App` and handed to each `HelpState`, so the corpus is
/// embedded once per session rather than on every `?` — with a remote
/// embedder that's ~65 HTTP calls per open otherwise.
#[derive(Default)]
pub struct SemanticState {
    /// One embedding per entry, in `entries` order. `None` until the
    /// background pass finishes (or forever, if embeddings are off).
    corpus: Option<Vec<Vec<f32>>>,
    /// The haystacks `corpus` was built from. The entry list changes
    /// with the active tab, so a corpus is only valid for a matching
    /// list.
    corpus_for: Vec<String>,
    /// Entry indices the last query matched semantically, best first.
    hits: Vec<usize>,
    /// The query `hits` corresponds to, so a stale result doesn't get
    /// shown against a newer query.
    hits_for: String,
    /// True while a pass is in flight, so we don't queue duplicates.
    running: bool,
}

impl SemanticState {
    /// Has the binding corpus been embedded? For tests.
    #[cfg(test)]
    pub fn has_corpus(&self) -> bool {
        self.corpus.is_some()
    }
}

/// Which keys the modal is listening for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelpMode {
    /// Vim navigation; letters are commands, not query text.
    #[default]
    Browse,
    /// The prompt is up; printable keys extend the query.
    Search,
}

/// What the shell should do after the modal has seen a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpKeyOutcome {
    /// The modal handled it (or deliberately ignored it); stay open.
    Consumed,
    /// Close the modal.
    Close,
}

pub struct HelpState {
    pub query: String,
    /// Where the modal was opened, for its title: `<tab> |
    /// profile:<name>` (the shell sets it; the tab bar that used to show
    /// both is gone). Empty: no context in the title.
    pub context: String,
    /// Browse or Search — see [`HelpMode`].
    pub mode: HelpMode,
    /// Selected sidebar category, in browse mode.
    pub category: usize,
    /// Cursor within the visible rows.
    pub cursor: usize,
    pub categories: Vec<String>,
    entries: Vec<Entry>,
    matcher: Matcher,
    /// Shared with `App`; see [`SemanticState`].
    semantic: Arc<Mutex<SemanticState>>,
    embed: Option<Arc<EmbeddingClient>>,
    rt: Option<tokio::runtime::Handle>,
}

/// A row as rendered.
///
/// Holds an *index* into `entries` rather than a reference, so a row
/// list doesn't keep `self` borrowed — `render` needs to read other
/// fields while iterating it.
struct Row {
    entry: usize,
    key_hl: Vec<usize>,
    desc_hl: Vec<usize>,
    /// Set for semantic suggestions, which didn't match literally.
    related: bool,
}

impl HelpState {
    /// Build the modal's contents from the focused pane's keys (`here`,
    /// first and selected), what you can type into (`typing`, the Type
    /// category: [`crate::global_help::type_section`]), the active tab's
    /// short list, the global bindings and the tab's reference.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        here: HelpSection,
        typing: HelpSection,
        global: Vec<HelpSection>,
        tab: Vec<HelpSection>,
        tab_name: &str,
        tab_hints: Vec<(&'static str, &'static str)>,
        embed: Option<Arc<EmbeddingClient>>,
        rt: Option<tokio::runtime::Handle>,
        semantic: Arc<Mutex<SemanticState>>,
    ) -> Self {
        let mut categories: Vec<String> = Vec::new();
        let mut entries: Vec<Entry> = Vec::new();

        // The focused pane's keys lead (category 0, selected on open):
        // the answer to "which key, from here?". Then the things you can
        // type into - the palette, the chat, the search - before any key
        // table. An empty one adds no category.
        for s in [here, typing] {
            if s.bindings.is_empty() {
                continue;
            }
            categories.push(s.title.to_string());
            let ci = categories.len() - 1;
            for (k, d) in s.bindings {
                entries.push(Entry {
                    key: k.to_string(),
                    desc: d.to_string(),
                    category: ci,
                });
            }
        }
        // Then the active tab's most-used keys.
        if !tab_hints.is_empty() {
            categories.push(format!("{tab_name} - most used"));
            let ci = categories.len() - 1;
            for (k, d) in tab_hints {
                entries.push(Entry {
                    key: k.to_string(),
                    desc: d.to_string(),
                    category: ci,
                });
            }
        }
        for sections in [global, tab] {
            for s in sections {
                categories.push(s.title.to_string());
                let ci = categories.len() - 1;
                for (k, d) in s.bindings {
                    entries.push(Entry {
                        key: k.to_string(),
                        desc: d.to_string(),
                        category: ci,
                    });
                }
            }
        }

        let state = Self {
            query: String::new(),
            mode: HelpMode::Browse,
            category: 0,
            cursor: 0,
            categories,
            entries,
            matcher: Matcher::new(Config::DEFAULT),
            semantic,
            embed,
            rt,
            context: String::new(),
        };
        state.spawn_corpus_embed();
        state
    }

    /// Embed every binding once, in the background.
    ///
    /// Kicked off when the modal opens rather than at startup: most
    /// sessions never press `?`, and this is the only thing that needs
    /// the vectors.
    fn spawn_corpus_embed(&self) {
        let (Some(embed), Some(rt)) = (self.embed.clone(), self.rt.clone()) else {
            return;
        };
        // Only when that costs no model load: the help modal must never
        // be the thing that pulls the bundled model into memory. With
        // the model absent the modal simply stays fuzzy-only.
        if !embed.is_enabled() || !embed.is_resident() {
            return;
        }
        let texts: Vec<String> = self.entries.iter().map(Entry::haystack).collect();
        {
            let mut sem = self.semantic.lock().unwrap_or_else(|e| e.into_inner());
            // Reuse a corpus built for this exact entry list; the list
            // changes with the active tab, so anything else is stale.
            if sem.running || (sem.corpus.is_some() && sem.corpus_for == texts) {
                return;
            }
            sem.corpus = None;
            sem.hits.clear();
            sem.hits_for.clear();
            sem.running = true;
        }
        let semantic = self.semantic.clone();
        rt.spawn(async move {
            let mut out = Vec::with_capacity(texts.len());
            for t in &texts {
                match embed.embed_if_resident(t).await {
                    Ok(v) => out.push(v),
                    // One failure means the backend isn't usable;
                    // don't hammer it for every remaining binding.
                    Err(_) => {
                        semantic.lock().unwrap_or_else(|e| e.into_inner()).running = false;
                        return;
                    }
                }
            }
            let mut sem = semantic.lock().unwrap_or_else(|e| e.into_inner());
            sem.corpus = Some(out);
            sem.corpus_for = texts;
            sem.running = false;
        });
    }

    /// Ask for a semantic pass over the current query.
    ///
    /// Cheap and idempotent: returns immediately if the corpus isn't
    /// ready, a pass is already running, or this query was already
    /// answered.
    fn request_semantic(&self) {
        if self.query.chars().count() < SEMANTIC_MIN_QUERY {
            return;
        }
        let (Some(embed), Some(rt)) = (self.embed.clone(), self.rt.clone()) else {
            return;
        };
        // Unloaded since the corpus was built: stay fuzzy-only rather
        // than reload it for a help query.
        if !embed.is_resident() {
            return;
        }
        let corpus = {
            let sem = self.semantic.lock().unwrap_or_else(|e| e.into_inner());
            if sem.running || sem.hits_for == self.query {
                return;
            }
            match sem.corpus.as_ref() {
                Some(c) => c.clone(),
                None => return,
            }
        };
        self.semantic.lock().unwrap_or_else(|e| e.into_inner()).running = true;
        let query = self.query.clone();
        let semantic = self.semantic.clone();
        rt.spawn(async move {
            let hits = match embed.embed_if_resident(&query).await {
                Ok(q) => {
                    let mut scored: Vec<(usize, f32)> = corpus
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (i, cosine(&q, v)))
                        .collect();
                    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
                    scored.into_iter().map(|(i, _)| i).collect()
                }
                Err(_) => Vec::new(),
            };
            let mut sem = semantic.lock().unwrap_or_else(|e| e.into_inner());
            sem.hits = hits;
            sem.hits_for = query;
            sem.running = false;
        });
    }

    /// Rows for the current query, in display order.
    fn rows(&mut self) -> Vec<Row> {
        if self.query.is_empty() {
            let cat = self.category;
            return self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.category == cat)
                .map(|(entry, _)| Row {
                    entry,
                    key_hl: Vec::new(),
                    desc_hl: Vec::new(),
                    related: false,
                })
                .collect();
        }

        let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut idx: Vec<u32> = Vec::new();
        let mut scored: Vec<(usize, u32, Vec<usize>)> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            let hay = e.haystack();
            buf.clear();
            idx.clear();
            let utf32 = Utf32Str::new(&hay, &mut buf);
            if let Some(score) = pattern.indices(utf32, &mut self.matcher, &mut idx) {
                idx.sort_unstable();
                idx.dedup();
                scored.push((i, score, idx.iter().map(|&i| i as usize).collect()));
            }
        }
        scored.sort_by_key(|(_, s, _)| std::cmp::Reverse(*s));

        let matched: std::collections::HashSet<usize> =
            scored.iter().map(|(i, _, _)| *i).collect();
        let mut rows: Vec<Row> = scored
            .iter()
            .map(|(i, _, hl)| {
                // Highlight indices are into "<key>  <desc>"; split them
                // back across the two columns.
                let klen = self.entries[*i].key.chars().count();
                Row {
                    entry: *i,
                    key_hl: hl.iter().copied().filter(|&p| p < klen).collect(),
                    desc_hl: hl.iter().filter_map(|&p| p.checked_sub(klen + 2)).collect(),
                    related: false,
                }
            })
            .collect();

        // Append what the embedder thinks is related but fuzzy missed.
        let sem = self.semantic.lock().unwrap_or_else(|e| e.into_inner());
        if sem.hits_for == self.query {
            for &i in sem.hits.iter() {
                if rows.len() >= scored.len() + SEMANTIC_LIMIT {
                    break;
                }
                if matched.contains(&i) {
                    continue;
                }
                rows.push(Row {
                    entry: i,
                    key_hl: Vec::new(),
                    desc_hl: Vec::new(),
                    related: true,
                });
            }
        }
        rows
    }

    /// The rows shown now as `(category title, key, description)`, in
    /// display order - what the shell's tests read.
    #[cfg(test)]
    pub(crate) fn shown(&mut self) -> Vec<(String, String, String)> {
        let rows = self.rows();
        rows.iter()
            .map(|r| {
                let e = &self.entries[r.entry];
                (
                    self.categories[e.category].clone(),
                    e.key.clone(),
                    e.desc.clone(),
                )
            })
            .collect()
    }

    /// Per-category hit counts for the sidebar, derived from an
    /// already-computed row list so the fuzzy pass runs once per frame.
    fn counts_from(&self, rows: &[Row]) -> Vec<usize> {
        let mut counts = vec![0usize; self.categories.len()];
        if self.query.is_empty() {
            for e in &self.entries {
                counts[e.category] += 1;
            }
        } else {
            for r in rows {
                counts[self.entries[r.entry].category] += 1;
            }
        }
        counts
    }

    pub fn move_cursor(&mut self, delta: i32) {
        let n = self.rows().len();
        if n == 0 {
            self.cursor = 0;
            return;
        }
        let next = (self.cursor as i32 + delta).rem_euclid(n as i32);
        self.cursor = next as usize;
    }

    /// Select the category titled `title` (browse mode, first row);
    /// false, and nothing changed, when there is none.
    pub fn select_category(&mut self, title: &str) -> bool {
        let Some(i) = self.categories.iter().position(|c| c == title) else {
            return false;
        };
        self.mode = HelpMode::Browse;
        self.category = i;
        self.cursor = 0;
        true
    }

    pub fn move_category(&mut self, delta: i32) {
        if self.categories.is_empty() {
            return;
        }
        let n = self.categories.len() as i32;
        self.category = (self.category as i32 + delta).rem_euclid(n) as usize;
        self.cursor = 0;
    }

    pub fn push_query(&mut self, c: char) {
        self.query.push(c);
        self.cursor = 0;
        self.request_semantic();
    }

    /// A terminal paste: its first line extends the query, opening the
    /// search prompt if it wasn't up.
    pub fn paste_query(&mut self, text: &str) {
        let line = kludge_tab_api::paste_line(text);
        if line.is_empty() {
            return;
        }
        self.mode = HelpMode::Search;
        self.query.push_str(&line);
        self.cursor = 0;
        self.request_semantic();
    }

    pub fn pop_query(&mut self) {
        self.query.pop();
        self.cursor = 0;
        self.request_semantic();
    }

    pub fn clear_query(&mut self) -> bool {
        if self.query.is_empty() {
            return false;
        }
        self.query.clear();
        self.cursor = 0;
        true
    }

    /// Move the cursor to the first row.
    pub fn jump_first(&mut self) {
        self.cursor = 0;
    }

    /// Move the cursor to the last row.
    pub fn jump_last(&mut self) {
        let n = self.rows().len();
        self.cursor = n.saturating_sub(1);
    }

    /// The modal's whole key state machine, kept pure so it can be
    /// tested without a tty. The shell closes the modal on [`Close`].
    ///
    /// [`Close`]: HelpKeyOutcome::Close
    pub fn handle_key(&mut self, key: KeyEvent) -> HelpKeyOutcome {
        // Modified keys are neither commands nor search text here; the
        // modal swallows them rather than letting Ctrl-D close it or
        // Alt-1 type a digit.
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return HelpKeyOutcome::Consumed;
        }
        match self.mode {
            HelpMode::Browse => self.handle_browse_key(key),
            HelpMode::Search => self.handle_search_key(key),
        }
    }

    fn handle_browse_key(&mut self, key: KeyEvent) -> HelpKeyOutcome {
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('?') => return HelpKeyOutcome::Close,
            // A query kept by `Enter` is the only thing Esc can undo
            // here; with nothing to clear it closes, so `Esc Esc` out
            // of a search still lands where it always did.
            KeyCode::Esc => {
                if !self.clear_query() {
                    return HelpKeyOutcome::Close;
                }
            }
            KeyCode::Char('/') => self.mode = HelpMode::Search,
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::PageDown => self.move_cursor(10),
            KeyCode::PageUp => self.move_cursor(-10),
            KeyCode::Char('g') | KeyCode::Home => self.jump_first(),
            KeyCode::Char('G') | KeyCode::End => self.jump_last(),
            // A kept query shows hits from every category, so the
            // sidebar means nothing until it's gone.
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => {
                self.clear_query();
                self.move_category(-1);
            }
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => {
                self.clear_query();
                self.move_category(1);
            }
            // Anything else is ignored — it must not land in the query.
            _ => {}
        }
        HelpKeyOutcome::Consumed
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> HelpKeyOutcome {
        match key.code {
            // Esc clears first and leaves the prompt; a second Esc, now
            // in Browse, closes.
            KeyCode::Esc => {
                self.clear_query();
                self.mode = HelpMode::Browse;
            }
            // Keep the hits up and hand the arrows back to vim.
            KeyCode::Enter => self.mode = HelpMode::Browse,
            KeyCode::Backspace => self.pop_query(),
            KeyCode::Down => self.move_cursor(1),
            KeyCode::Up => self.move_cursor(-1),
            KeyCode::PageDown => self.move_cursor(10),
            KeyCode::PageUp => self.move_cursor(-10),
            // No j/k arm: they're ordinary search text in this mode.
            KeyCode::Char(c) => self.push_query(c),
            _ => {}
        }
        HelpKeyOutcome::Consumed
    }

    pub fn render(&mut self, frame: &mut Frame) {
        // Poll for a semantic result that landed since the last frame.
        self.request_semantic();

        let area = centered_rect(frame.area(), 78, 82);
        kludge_tab_api::overlay::clear(frame, area);

        let searching = !self.query.is_empty();
        let total = self.entries.len();
        let rows = self.rows();
        let counts = self.counts_from(&rows);
        let hits = rows.len();

        let at = if self.context.is_empty() {
            String::new()
        } else {
            format!(" - {}", self.context)
        };
        let title = if searching {
            format!(" keybindings{at} - {hits} of {total} match ")
        } else {
            format!(" keybindings{at} - {total} across {} categories ", counts.len())
        };
        let outer = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = outer.inner(area);
        frame.render_widget(outer, area);

        // The detail line: the selected row's whole text, under the
        // rows and above the prompt (a separator row first).
        let detail = self.detail_lines(&rows, inner.width as usize);
        let detail_h = if detail.is_empty() {
            0
        } else {
            detail.len() as u16 + 1
        };
        let chunks = Layout::vertical([
            Constraint::Fill(1),          // body
            Constraint::Length(detail_h), // detail
            Constraint::Length(1),        // prompt / hints
        ])
        .split(inner);
        if detail_h > 0 {
            frame.render_widget(
                Paragraph::new(detail).block(
                    Block::default()
                        .borders(Borders::TOP)
                        .border_style(Style::default().fg(Color::DarkGray)),
                ),
                chunks[1],
            );
        }

        let body =
            Layout::horizontal([Constraint::Length(26), Constraint::Fill(1)]).split(chunks[0]);

        // Category sidebar.
        let side: Vec<Line> = self
            .categories
            .iter()
            .zip(counts.iter())
            .enumerate()
            .map(|(i, (name, n))| {
                // Nothing is selected while a query is up: the rows
                // then span every category, so highlighting one lies.
                let selected = !searching && self.mode == HelpMode::Browse && i == self.category;
                let dim = *n == 0;
                let style = if selected {
                    Style::default().fg(Color::Black).bg(Color::LightMagenta)
                } else if dim {
                    Style::default().fg(Color::DarkGray)
                } else {
                    Style::default().fg(Color::Gray)
                };
                // Truncate rather than pad-only: a long category name
                // would otherwise push its count off the sidebar.
                let label: String = if name.chars().count() > 20 {
                    name.chars().take(17).chain("...".chars()).collect()
                } else {
                    name.clone()
                };
                Line::from(vec![
                    Span::styled(format!(" {label:<20}"), style),
                    Span::styled(format!("{n:>3} "), style.fg(Color::DarkGray)),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(side).block(
                Block::default()
                    .borders(Borders::RIGHT)
                    .border_style(Style::default().fg(Color::DarkGray)),
            ),
            body[0],
        );

        // Rows. A row can be several *visual* lines once its
        // description is wrapped, so scrolling is computed over the
        // visual-line list while the cursor keeps addressing rows.
        let height = body[1].height as usize;
        let (lines, first_line) = self.row_lines(&rows, body[1].width as usize, searching);
        let start = scroll_start(&first_line, lines.len(), self.cursor, height);
        let visible: Vec<Line> = lines.into_iter().skip(start).take(height).collect();
        frame.render_widget(
            Paragraph::new(if visible.is_empty() {
                vec![Line::from(Span::styled(
                    "  no bindings match",
                    Style::default().fg(Color::DarkGray),
                ))]
            } else {
                visible
            }),
            body[1],
        );

        // The bottom line is the prompt while searching, and the key
        // hints otherwise — it's a prompt, not a title, so it lives
        // where the user is typing rather than above the panes.
        frame.render_widget(Paragraph::new(self.bottom_line(chunks[2].width)), chunks[2]);
        if self.mode == HelpMode::Search {
            // ` / ` then the query (the placeholder keeps the cursor at 0).
            let typed = Span::raw(self.query.clone()).width() as u16;
            let x = chunks[2].x.saturating_add(3).saturating_add(typed);
            kludge_tab_api::place_cursor(frame, chunks[2], x, chunks[2].y);
        }
    }

    /// Width of the key column for the rows currently on screen.
    ///
    /// Measured per render rather than fixed: a category of `:w` / `dd`
    /// shouldn't indent its descriptions 18 columns, and a category
    /// with `<leader> o · <leader> d p` in it needs more than 18 or the
    /// columns stop lining up on exactly that row.
    fn key_column_width(&self, rows: &[Row]) -> usize {
        rows.iter()
            .map(|r| self.entries[r.entry].key.chars().count())
            .max()
            .unwrap_or(KEY_COL_MIN)
            .clamp(KEY_COL_MIN, KEY_COL_MAX)
    }

    /// Lay the rows out as visual lines, returning the lines plus a map
    /// from row index to that row's *first* visual line.
    ///
    /// Kept separate from [`HelpState::render`] and free of any `Frame`
    /// so the layout can be asserted on in unit tests.
    fn row_lines(
        &self,
        rows: &[Row],
        width: usize,
        searching: bool,
    ) -> (Vec<Line<'static>>, Vec<usize>) {
        let key_w = self.key_column_width(rows);
        let desc_col = MARKER_W + key_w + KEY_GAP;
        let desc_w = width.saturating_sub(desc_col).max(1);

        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut first_line: Vec<usize> = Vec::with_capacity(rows.len());

        for (i, r) in rows.iter().enumerate() {
            first_line.push(lines.len());
            let entry = &self.entries[r.entry];

            // Key column: truncated to fit, with the match highlights
            // clipped to what survived the truncation.
            let key = truncate_to(&entry.key, key_w);
            let shown = key.chars().count();
            let key_hl: Vec<usize> = r.key_hl.iter().copied().filter(|&p| p < shown).collect();
            let mut head = vec![Span::styled(
                if i == self.cursor { " ▌" } else { "  " },
                Style::default().fg(Color::LightMagenta),
            )];
            head.extend(highlight(
                &key,
                &key_hl,
                Style::default().fg(Color::LightCyan).bold(),
            ));
            head.push(Span::raw(" ".repeat(key_w - shown + KEY_GAP)));

            // Description column, cut to one line with `...` (the
            // selected row's whole text is the detail line), then the
            // trailing tag - kept whole while the description keeps
            // `MIN_DESC` columns, else dropped.
            let desc = highlight(&entry.desc, &r.desc_hl, Style::default().fg(Color::White));
            let tag = if r.related {
                Some(Span::styled(
                    "  ~related",
                    Style::default().fg(Color::DarkGray).italic(),
                ))
            } else if searching {
                Some(Span::styled(
                    format!("  {}", self.categories[entry.category]),
                    Style::default().fg(Color::DarkGray),
                ))
            } else {
                None
            };
            let tag = tag.filter(|t| desc_w >= t.content.chars().count() + MIN_DESC);
            let room = desc_w - tag.as_ref().map_or(0, |t| t.content.chars().count());
            let mut spans = std::mem::take(&mut head);
            spans.extend(cut_spans(&desc, room));
            spans.extend(tag);
            lines.push(Line::from(spans));
        }
        (lines, first_line)
    }

    /// The detail line under the rows: the selected row's key and its
    /// whole description, wrapped to `width` (at most [`DETAIL_LINES`]
    /// lines, `...` past them). Empty with no row selected.
    fn detail_lines(&self, rows: &[Row], width: usize) -> Vec<Line<'static>> {
        let Some(r) = rows.get(self.cursor) else {
            return Vec::new();
        };
        let entry = &self.entries[r.entry];
        let mut text = vec![
            Span::styled(
                entry.key.clone(),
                Style::default().fg(Color::LightCyan).bold(),
            ),
            Span::raw("  "),
        ];
        text.extend(highlight(
            &entry.desc,
            &r.desc_hl,
            Style::default().fg(Color::White),
        ));
        wrap_spans(&text, width.saturating_sub(2), DETAIL_LINES)
            .into_iter()
            .map(|mut l| {
                l.insert(0, Span::raw("  "));
                Line::from(l)
            })
            .collect()
    }

    /// The prompt (Search) or the hint text (Browse) for the bottom row.
    fn bottom_line(&self, width: u16) -> Line<'static> {
        let dim = Style::default().fg(Color::DarkGray);
        if self.mode != HelpMode::Search {
            let hint = if self.query.is_empty() {
                "  h/l Left/Right category | j/k Up/Down move | / search | q close"
            } else {
                "  j/k Up/Down move | / edit | Esc clear | q close"
            };
            return Line::from(Span::styled(hint, dim));
        }

        let shown = if self.query.is_empty() {
            "type to search...".to_string()
        } else {
            self.query.clone()
        };
        let text_style = if self.query.is_empty() {
            dim
        } else {
            Style::default().fg(Color::White).bold()
        };
        let mut spans = vec![
            Span::styled(" / ", Style::default().fg(Color::LightMagenta)),
            Span::styled(shown.clone(), text_style),
        ];
        // Right-align the reminder when there's room; drop it when the
        // query has grown into the space instead of wrapping the line.
        let hint = "Enter keep | Esc clear  ";
        let used = 3 + shown.chars().count();
        let need = used + hint.chars().count() + 2;
        if (width as usize) >= need {
            spans.push(Span::raw(
                " ".repeat(width as usize - used - hint.chars().count()),
            ));
            spans.push(Span::styled(hint, dim));
        }
        Line::from(spans)
    }
}

/// Split `text` into spans, emphasising the characters at `hl`.
fn highlight(text: &str, hl: &[usize], base: Style) -> Vec<Span<'static>> {
    if hl.is_empty() {
        return vec![Span::styled(text.to_string(), base)];
    }
    let accent = Style::default()
        .fg(Color::LightYellow)
        .add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut buf_hot = false;
    for (i, ch) in text.chars().enumerate() {
        let hot = hl.contains(&i);
        if hot != buf_hot && !buf.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut buf),
                if buf_hot { accent } else { base },
            ));
        }
        buf_hot = hot;
        buf.push(ch);
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, if buf_hot { accent } else { base }));
    }
    spans
}

/// Shorten `text` to `width` columns, marking the cut with an ellipsis.
/// Same shape as the sidebar's category truncation.
fn truncate_to(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    if width < 3 {
        return text.chars().take(width).collect();
    }
    text.chars().take(width - 3).chain("...".chars()).collect()
}

/// A styled run cut to `width` columns: as it is when it fits, else its
/// first `width - 3` characters (styles kept) and `...`.
fn cut_spans(spans: &[Span<'static>], width: usize) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    if total <= width {
        return spans.to_vec();
    }
    let keep = width.saturating_sub(3);
    let mut out = Vec::new();
    let mut left = keep;
    let mut last = Style::default();
    for s in spans {
        if left == 0 {
            break;
        }
        let part: String = s.content.chars().take(left).collect();
        left -= part.chars().count();
        last = s.style;
        out.push(Span::styled(part, s.style));
    }
    out.push(Span::styled(".".repeat(3.min(width)), last));
    out
}

/// Word-wrap a styled run into `width`-column lines, at most `max_lines`
/// of them.
///
/// Works on `(char, Style)` pairs rather than whole spans so a word may
/// straddle a span boundary: the fuzzy highlighter emits one span per
/// run of matched/unmatched characters, and those runs must keep their
/// style wherever the wrap puts them. Breaks on whitespace; a single
/// word longer than the column is hard-broken. The final line gets an
/// ellipsis when text was dropped.
fn wrap_spans(spans: &[Span<'static>], width: usize, max_lines: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let mut chars: Vec<(char, Style)> = Vec::new();
    for s in spans {
        for c in s.content.chars() {
            chars.push((c, s.style));
        }
    }

    let mut lines: Vec<Vec<(char, Style)>> = Vec::new();
    let mut cur: Vec<(char, Style)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].0.is_whitespace() {
            // Whitespace never starts a line: it is either padding
            // inside one or the break itself.
            if !cur.is_empty() {
                if cur.len() < width {
                    cur.push(chars[i]);
                } else {
                    lines.push(std::mem::take(&mut cur));
                }
            }
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].0.is_whitespace() {
            i += 1;
        }
        let word = &chars[start..i];
        if word.len() > width {
            for &c in word {
                if cur.len() == width {
                    lines.push(std::mem::take(&mut cur));
                }
                cur.push(c);
            }
        } else {
            if cur.len() + word.len() > width {
                lines.push(std::mem::take(&mut cur));
            }
            cur.extend_from_slice(word);
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }

    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            last.truncate(width.saturating_sub(3));
            let style = last.last().map(|(_, s)| *s).unwrap_or_default();
            last.extend(std::iter::repeat_n(('.', style), 3.min(width)));
        }
    }

    lines
        .into_iter()
        .map(|line| {
            let mut out: Vec<Span<'static>> = Vec::new();
            let mut buf = String::new();
            let mut style: Option<Style> = None;
            for (c, st) in line {
                if style != Some(st) {
                    if !buf.is_empty() {
                        out.push(Span::styled(
                            std::mem::take(&mut buf),
                            style.unwrap_or_default(),
                        ));
                    }
                    style = Some(st);
                }
                buf.push(c);
            }
            if !buf.is_empty() {
                out.push(Span::styled(buf, style.unwrap_or_default()));
            }
            out
        })
        .collect()
}

/// First visual line to draw, so the cursor's row is fully on screen.
///
/// `first_line[r]` is row `r`'s first visual line. Keeps the old
/// "cursor sits near the bottom" feel: with one line per row this is
/// exactly the previous `cursor - (height - 2)`.
fn scroll_start(first_line: &[usize], total: usize, cursor: usize, height: usize) -> usize {
    if height == 0 || first_line.is_empty() {
        return 0;
    }
    let cursor = cursor.min(first_line.len() - 1);
    let top = first_line[cursor];
    let end = first_line.get(cursor + 1).copied().unwrap_or(total);
    (end + 1).saturating_sub(height).min(top)
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
}

fn centered_rect(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    use ratatui::layout::Flex;
    let v = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(v)[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(title: &'static str, rows: &[(&'static str, &'static str)]) -> HelpSection {
        HelpSection {
            title,
            bindings: rows.to_vec(),
        }
    }

    /// A state whose only category is `sections[0]` — no tab hints, so
    /// browse mode starts on the rows the test declared.
    fn state_from(sections: Vec<HelpSection>) -> HelpState {
        HelpState::new(
            section("Here", &[]),
            section("Type", &[]),
            sections,
            Vec::new(),
            "Editor",
            Vec::new(),
            None,
            None,
            Arc::new(Mutex::new(SemanticState::default())),
        )
    }

    /// `HelpSection` holds `&'static str`; tests build their strings.
    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn row(entry: usize, desc_hl: Vec<usize>) -> Row {
        Row {
            entry,
            key_hl: Vec::new(),
            desc_hl,
            related: false,
        }
    }

    fn state() -> HelpState {
        HelpState::new(
            section("Here", &[]),
            section("Type", &[]),
            vec![section(
                "Global",
                &[("q", "Quit"), ("?", "Toggle help overlay"), ("i", "Focus chat input")],
            )],
            vec![section("Editor", &[(":w", "Save the buffer"), ("dd", "Delete line")])],
            "Editor",
            vec![("j/k", "move")],
            None,
            None,
            Arc::new(Mutex::new(SemanticState::default())),
        )
    }

    /// The focused pane's keys come first and are what the modal opens
    /// on; an empty "Here" adds no category.
    #[test]
    fn the_here_section_leads_and_is_selected() {
        let s = HelpState::new(
            section(
                "Here: status pane",
                &[("s", "Stage the file"), ("c", "Commit")],
            ),
            section("Type", &[]),
            vec![section("Global", &[("q", "Quit")])],
            vec![section("Editor", &[(":w", "Save")])],
            "Git",
            vec![("j/k", "move")],
            None,
            None,
            Arc::new(Mutex::new(SemanticState::default())),
        );
        assert_eq!(s.categories[0], "Here: status pane");
        assert_eq!(s.category, 0, "selected on open");
        assert_eq!(s.categories[1], "Git - most used");
        let mut s = s;
        let keys: Vec<String> = s
            .rows()
            .iter()
            .map(|r| s.entries[r.entry].key.clone())
            .collect();
        assert_eq!(keys, ["s", "c"]);
        // `/` search still reaches every category, Here included.
        for c in "commit".chars() {
            s.push_query(c);
        }
        assert!(s.rows().iter().any(|r| s.entries[r.entry].key == "c"));
        assert_eq!(state().categories[0], "Editor - most used");
    }

    /// Type comes right after Here and before the tab's most used keys
    /// and every key table; Here stays selected on open, and an empty
    /// Here leaves Type first.
    #[test]
    fn type_follows_here_and_leads_the_key_tables() {
        let build = |here: HelpSection| {
            HelpState::new(
                here,
                section("Type", &[("F4", "Open the command palette")]),
                vec![section("Global", &[("q", "Quit")])],
                vec![section("Editor", &[(":w", "Save")])],
                "Git",
                vec![("j/k", "move")],
                None,
                None,
                Arc::new(Mutex::new(SemanticState::default())),
            )
        };
        let s = build(section("Here: status pane", &[("s", "Stage the file")]));
        assert_eq!(
            s.categories,
            [
                "Here: status pane",
                "Type",
                "Git - most used",
                "Global",
                "Editor"
            ]
        );
        assert_eq!(s.category, 0, "Here is selected on open");
        let s = build(section("Here", &[]));
        assert_eq!(s.categories[0], "Type");
    }

    #[test]
    fn browse_mode_shows_one_category_at_a_time() {
        let mut s = state();
        // Category 0 is the tab's "most used" list.
        assert_eq!(s.rows().len(), 1);
        s.move_category(1);
        assert_eq!(s.categories[s.category], "Global");
        assert_eq!(s.rows().len(), 3);
    }

    #[test]
    fn search_ranks_across_every_category() {
        let mut s = state();
        for c in "quit".chars() {
            s.push_query(c);
        }
        let rows = s.rows();
        assert!(!rows.is_empty());
        assert_eq!(
            s.entries[rows[0].entry].key, "q",
            "exact word should rank first"
        );
    }

    #[test]
    fn search_highlights_the_matched_characters() {
        let mut s = state();
        for c in "save".chars() {
            s.push_query(c);
        }
        let rows = s.rows();
        let hit = rows
            .iter()
            .find(|r| s.entries[r.entry].key == ":w")
            .expect("found :w");
        assert!(
            !hit.desc_hl.is_empty(),
            "matched chars in the description should be highlighted"
        );
    }

    #[test]
    fn counts_track_where_hits_landed() {
        let mut s = state();
        for c in "delete".chars() {
            s.push_query(c);
        }
        let rows = s.rows();
        let counts = s.counts_from(&rows);
        let editor = s.categories.iter().position(|c| c == "Editor").unwrap();
        assert!(counts[editor] > 0);
    }

    #[test]
    fn clearing_the_query_returns_to_browse() {
        let mut s = state();
        s.push_query('q');
        assert!(s.clear_query());
        assert!(!s.clear_query(), "already empty");
        assert!(s.query.is_empty());
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Feed a string of printable keys.
    fn type_keys(s: &mut HelpState, keys: &str) -> HelpKeyOutcome {
        let mut out = HelpKeyOutcome::Consumed;
        for c in keys.chars() {
            out = s.handle_key(key(KeyCode::Char(c)));
        }
        out
    }

    #[test]
    fn browse_keys_navigate_and_do_not_type() {
        let mut s = state();
        // The "most used" category has a single row; move to one with
        // more so `j` has somewhere to go.
        let out = s.handle_key(key(KeyCode::Char('l')));
        assert_eq!(out, HelpKeyOutcome::Consumed);
        assert_eq!(s.categories[s.category], "Global");
        let out = s.handle_key(key(KeyCode::Char('j')));
        assert_eq!(out, HelpKeyOutcome::Consumed);
        assert_eq!(s.cursor, 1, "j moves the cursor");
        assert!(s.query.is_empty(), "browse keys must never reach the query");
        assert_eq!(s.handle_key(key(KeyCode::Char('q'))), HelpKeyOutcome::Close);
    }

    #[test]
    fn slash_enters_search_and_letters_type() {
        let mut s = state();
        s.handle_key(key(KeyCode::Char('/')));
        assert_eq!(s.mode, HelpMode::Search);
        type_keys(&mut s, "jk");
        assert_eq!(s.query, "jk");
        assert_eq!(s.mode, HelpMode::Search);
    }

    #[test]
    fn enter_keeps_the_query_and_returns_to_browse() {
        let mut s = state();
        s.handle_key(key(KeyCode::Char('/')));
        type_keys(&mut s, "ab");
        s.handle_key(key(KeyCode::Enter));
        assert_eq!(s.mode, HelpMode::Browse);
        assert_eq!(s.query, "ab");
        s.handle_key(key(KeyCode::Char('j')));
        assert_eq!(s.query, "ab", "j navigates the hits, it doesn't type");
    }

    #[test]
    fn esc_clears_then_closes() {
        let mut s = state();
        s.handle_key(key(KeyCode::Char('/')));
        type_keys(&mut s, "ab");
        assert_eq!(s.handle_key(key(KeyCode::Esc)), HelpKeyOutcome::Consumed);
        assert_eq!(s.mode, HelpMode::Browse);
        assert!(s.query.is_empty());
        assert_eq!(s.handle_key(key(KeyCode::Esc)), HelpKeyOutcome::Close);
    }

    /// `Enter` keeps the query, so the next `Esc` has something to undo
    /// — it must clear it rather than close, which is what the footer
    /// promises ("Esc clear · q close").
    #[test]
    fn esc_clears_a_kept_query_before_it_closes() {
        let mut s = state();
        s.handle_key(key(KeyCode::Char('/')));
        type_keys(&mut s, "ab");
        s.handle_key(key(KeyCode::Enter));
        assert_eq!(s.handle_key(key(KeyCode::Esc)), HelpKeyOutcome::Consumed);
        assert!(s.query.is_empty());
        assert_eq!(s.handle_key(key(KeyCode::Esc)), HelpKeyOutcome::Close);
    }

    #[test]
    fn h_or_l_with_a_kept_query_clears_it() {
        let mut s = state();
        s.handle_key(key(KeyCode::Char('/')));
        type_keys(&mut s, "save");
        s.handle_key(key(KeyCode::Enter));
        assert_eq!(s.query, "save");
        s.handle_key(key(KeyCode::Char('l')));
        assert!(s.query.is_empty(), "sidebar means nothing searching");
        assert_eq!(s.categories[s.category], "Global");
    }

    /// Without an embedding client the modal must still work — just
    /// without the related suggestions.
    #[test]
    fn semantic_is_a_no_op_when_embeddings_are_unavailable() {
        let mut s = state();
        for c in "close the window".chars() {
            s.push_query(c);
        }
        assert!(s.rows().iter().all(|r| !r.related));
    }

    #[test]
    fn key_column_width_adapts_and_truncates() {
        let long = "<leader> o · <leader> d p";
        assert_eq!(long.chars().count(), 25, "the real binding this broke on");
        let mut s = state_from(vec![section(
            "Wide",
            &[(long, "toggle debug-output panel"), ("q", "Quit")],
        )]);
        let rows = s.rows();
        assert_eq!(s.key_column_width(&rows), KEY_COL_MAX);

        let (lines, first) = s.row_lines(&rows, 80, false);
        let head = text(&lines[first[0]]);
        assert!(
            head.contains("..."),
            "an over-long key is truncated: {head:?}"
        );

        // Both rows start their description at the same column — the
        // whole point: a wide key used to shove its own description
        // left of every other row's.
        let desc_col = MARKER_W + KEY_COL_MAX + KEY_GAP;
        for (i, want) in [(0usize, "toggle"), (1, "Quit")] {
            let chars: Vec<char> = text(&lines[first[i]]).chars().collect();
            let got: String = chars[desc_col..].iter().collect();
            assert!(got.starts_with(want), "row {i} description column: {got:?}");
        }

        // ...and a category of short keys does not indent to 18.
        let mut narrow = state_from(vec![section(
            "Narrow",
            &[("Ctrl+A", "start of line"), ("q", "Quit")],
        )]);
        let rows = narrow.rows();
        assert_eq!(narrow.key_column_width(&rows), KEY_COL_MIN);
    }

    /// Every row is one line, its description cut with `...`; the
    /// selected row's whole text is the detail line, wrapped.
    #[test]
    fn rows_are_one_line_and_the_detail_holds_the_whole_text() {
        let desc = leak("word ".repeat(40).trim_end().to_string());
        let mut s = state_from(vec![section("Long", &[("q", desc), ("w", "short")])]);
        let rows = s.rows();
        let width = 60;
        let (lines, first) = s.row_lines(&rows, width, false);
        assert_eq!(lines.len(), 2, "one line a row");
        assert_eq!(first, vec![0, 1]);
        let t = text(&lines[0]);
        assert_eq!(t.chars().count(), width, "{t:?}");
        assert!(t.ends_with("..."), "{t:?}");
        assert!(text(&lines[0]).starts_with(" ▌"));
        assert!(text(&lines[1]).starts_with("  w"));
        // The detail: the key, then every word of the description.
        let detail: String = s
            .detail_lines(&rows, 100)
            .iter()
            .map(|l| text(l).trim().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(detail.starts_with("q  word"), "{detail}");
        assert_eq!(detail.matches("word").count(), 40, "{detail}");
        assert!(!detail.contains("..."));
    }

    /// A search hit inside the cut part keeps its highlight; the tag
    /// stays whole at the row's end.
    #[test]
    fn a_cut_row_keeps_its_highlights_and_its_tag() {
        let owned = format!("zebra {}", "alpha ".repeat(20));
        let s = state_from(vec![section("Hl", &[("q", leak(owned))])]);
        let (lines, _) = s.row_lines(&[row(0, vec![0])], 60, true);
        assert_eq!(lines.len(), 1);
        let hot = lines[0]
            .spans
            .iter()
            .find(|sp| sp.content.contains('z'))
            .expect("the highlighted char survives the cut");
        assert_eq!(hot.style.fg, Some(Color::LightYellow));
        let t = text(&lines[0]);
        assert!(t.ends_with("...  Hl"), "{t:?}");
        assert!(t.chars().count() <= 60, "{t:?}");
    }

    /// Text snapshot: the modal at 100x24 on a topic, the second row
    /// selected - one line a row, the detail line under them.
    #[test]
    fn the_modal_on_a_topic_snapshot() {
        let mut s = state_from(vec![section(
            "Editor - splits",
            &[
                (
                    "<leader> w v",
                    "Split the pane vertically: the new pane shows the same buffer, and the focus moves to it",
                ),
                (
                    "<leader> w s",
                    "Split the pane horizontally, the new pane below the old one, the focus moving to the new pane, which shows the same buffer",
                ),
                ("<leader> w q", "Close the pane"),
            ],
        )]);
        s.cursor = 1;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        term.draw(|f| s.render(f)).unwrap();
        let buf = term.backend().buffer().clone();
        let screen: Vec<String> = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        let shown = screen.join("\n");
        println!("{shown}");
        assert_eq!(shown, MODAL_SNAPSHOT);
    }

    const MODAL_SNAPSHOT: &str = "

           ┌ keybindings - 3 across 1 categories ───────────────────────────────────────┐
           │ Editor - splits       3 │  <leader> w v  Split the pane vertically: the ...│
           │                         │ ▌<leader> w s  Split the pane horizontally, th...│
           │                         │  <leader> w q  Close the pane                    │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │                         │                                                  │
           │────────────────────────────────────────────────────────────────────────────│
           │  <leader> w s  Split the pane horizontally, the new pane below the old one,│
           │  the focus moving to the new pane, which shows the same buffer             │
           │  h/l Left/Right category | j/k Up/Down move | / search | q close           │
           └────────────────────────────────────────────────────────────────────────────┘

";

    /// Scrolling counts visual lines now; the cursor's row must land
    /// wholly on screen, and with one line per row the window must be
    /// exactly where it always was.
    #[test]
    fn scrolling_keeps_the_cursor_row_fully_visible() {
        let flat: Vec<usize> = (0..20).collect();
        assert_eq!(scroll_start(&flat, 20, 0, 10), 0);
        assert_eq!(scroll_start(&flat, 20, 15, 10), 15 + 2 - 10);

        // Row 2 is three lines tall (lines 3,4,5) in a 4-line window:
        // its last line plus one must fit, and its first must show.
        let tall = vec![0, 1, 3, 6];
        assert_eq!(scroll_start(&tall, 7, 2, 4), 3);
        assert_eq!(scroll_start(&tall, 7, 0, 4), 0);
    }
}
