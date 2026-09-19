//! The `?` keybinding modal.
//!
//! kludge has enough bindings that a hint bar along the bottom stopped
//! being a reference and started being wallpaper. This replaces it with
//! a searchable modal, shaped after plyterm's: a category sidebar with
//! per-category hit counts on the left, rows on the right, and a prompt
//! on the bottom line.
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
//! the modal is exactly the fuzzy one.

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
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Minimum query length before the semantic pass is worth running.
/// Below this, fuzzy is both faster and more precise.
const SEMANTIC_MIN_QUERY: usize = 3;

/// How many semantic suggestions to append.
const SEMANTIC_LIMIT: usize = 6;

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
    /// Build the modal's contents from the global bindings, the active
    /// tab's reference, and the tab's own short list.
    pub fn new(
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

        // The active tab's most-used keys lead, since that's what the
        // hint bar used to put in front of you.
        if !tab_hints.is_empty() {
            categories.push(format!("{tab_name} — most used"));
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
        if !embed.is_enabled() {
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
                match embed.embed(t).await {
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
            let hits = match embed.embed(&query).await {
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
        frame.render_widget(Clear, area);

        let searching = !self.query.is_empty();
        let total = self.entries.len();
        let rows = self.rows();
        let counts = self.counts_from(&rows);
        let hits = rows.len();

        let title = if searching {
            format!(" keybindings — {hits} of {total} match ")
        } else {
            format!(" keybindings — {total} across {} categories ", counts.len())
        };
        let outer = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = outer.inner(area);
        frame.render_widget(outer, area);

        let chunks = Layout::vertical([
            Constraint::Fill(1),   // body
            Constraint::Length(1), // prompt / hints
        ])
        .split(inner);

        let body = Layout::horizontal([Constraint::Length(26), Constraint::Fill(1)])
            .split(chunks[0]);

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
                    name.chars().take(19).chain(std::iter::once('…')).collect()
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

        // Rows.
        let height = body[1].height as usize;
        let start = self.cursor.saturating_sub(height.saturating_sub(2));
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(i, r)| {
                let cursor = i == self.cursor;
                let mut spans = vec![Span::styled(
                    if cursor { " ▌" } else { "  " },
                    Style::default().fg(Color::LightMagenta),
                )];
                spans.extend(highlight(
                    &self.entries[r.entry].key,
                    &r.key_hl,
                    Style::default().fg(Color::LightCyan).bold(),
                ));
                let pad = 18usize.saturating_sub(self.entries[r.entry].key.chars().count());
                spans.push(Span::raw(" ".repeat(pad + 2)));
                spans.extend(highlight(
                    &self.entries[r.entry].desc,
                    &r.desc_hl,
                    Style::default().fg(Color::White),
                ));
                if r.related {
                    spans.push(Span::styled(
                        "  ~related",
                        Style::default().fg(Color::DarkGray).italic(),
                    ));
                } else if searching {
                    spans.push(Span::styled(
                        format!("  {}", self.categories[self.entries[r.entry].category]),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                Line::from(spans)
            })
            .collect();
        let empty = lines.is_empty();
        frame.render_widget(
            Paragraph::new(if empty {
                vec![Line::from(Span::styled(
                    "  no bindings match",
                    Style::default().fg(Color::DarkGray),
                ))]
            } else {
                lines
            }),
            body[1],
        );

        // The bottom line is the prompt while searching, and the key
        // hints otherwise — it's a prompt, not a title, so it lives
        // where the user is typing rather than above the panes.
        frame.render_widget(Paragraph::new(self.bottom_line(chunks[1].width)), chunks[1]);
    }

    /// The prompt (Search) or the hint text (Browse) for the bottom row.
    fn bottom_line(&self, width: u16) -> Line<'static> {
        let dim = Style::default().fg(Color::DarkGray);
        if self.mode != HelpMode::Search {
            let hint = if self.query.is_empty() {
                "  h/l ←→ category · j/k ↑↓ move · / search · q close"
            } else {
                "  j/k ↑↓ move · / edit · Esc clear · q close"
            };
            return Line::from(Span::styled(hint, dim));
        }

        let shown = if self.query.is_empty() {
            "type to search…".to_string()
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
            Span::styled("▏", Style::default().fg(Color::LightMagenta)),
        ];
        // Right-align the reminder when there's room; drop it when the
        // query has grown into the space instead of wrapping the line.
        let hint = "Enter keep · Esc clear  ";
        let used = 4 + shown.chars().count();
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

    fn state() -> HelpState {
        HelpState::new(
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
}
