//! A Google search as text in the panel (3.41.0, `sources::browser::text`):
//! Enter on a search row opens Browser's results level with the words in
//! the field, a search row's search that came back without results opens
//! the page, and `Ctrl+c` at the level copies the AI Overview (3.44.0: or
//! the highlighted answer block). 3.44.0: the level is a hit list with the
//! preview pane beside it (`app/preview.rs`, `sources::browser::pane`).

use super::*;

impl PluckApp {
    /// Whether the panel shows Browser's results level.
    fn at_text_results(&self) -> bool {
        self.open_source() == Some(SourceId::Browser)
            && self
                .view
                .trail()
                .is_some_and(|t| t.path == [sources::browser::TOP_RESULTS])
    }

    /// `Op::Results`: Browser's results level, `typed` in the field, engine
    /// `engine` searching it at once. From the main menu, Browser opens
    /// first (Left goes back to its top, Esc there to the menu).
    pub(super) fn open_text_results(&mut self, engine: usize, typed: &str) {
        let Some(b) = self.registry.browser.as_mut() else {
            return;
        };
        b.begin_text(engine, typed);
        if self.at_text_results() {
            self.query = typed.to_string();
            self.selected = 0;
            return;
        }
        if self.open_source() != Some(SourceId::Browser) || self.depth() != 0 {
            let from_root =
                matches!(self.view, View::Root | View::Group { .. }) || self.opened_from_root();
            self.enter_view(View::open(SourceId::Browser, 0, from_root));
        }
        self.descend(sources::browser::TOP_RESULTS);
        self.query = typed.to_string();
        self.search_from = None;
        self.selected = 0;
    }

    /// Each frame: a search row's text search that came back without
    /// results opens the results page (and Ermine says why), while the
    /// level still shows; elsewhere it is dropped. Away from the level, a
    /// wait for the Ermine Enter started stops; at it, once that Ermine
    /// answered or its results came, the panel takes the focus back if
    /// Ermine's window took it.
    pub(super) fn drive_text_results(&mut self, ctx: &egui::Context) {
        let at = self.visible && self.at_text_results();
        if let Some(b) = self.registry.browser.as_mut() {
            if !at {
                b.text_leave();
            }
            if b.take_raise() && at && !self.focused {
                say!("panel: Ermine came up behind the panel's search; raising the panel");
                crate::platform::raise_window();
            }
        }
        let Some(op) = self
            .registry
            .browser
            .as_mut()
            .and_then(|b| b.take_fallback())
        else {
            return;
        };
        if self.visible && self.detail.is_none() && self.at_text_results() {
            self.browser_op(ctx, op);
        }
    }

    /// `Ctrl+c` at the results level: the AI Overview's text (3.44.0: on
    /// an answer block's row, that block). True when it acted.
    pub(super) fn text_results_chords(&mut self, chord: &impl Fn(Key) -> bool) -> bool {
        if !self.at_text_results() || !chord(Key::C) {
            return false;
        }
        let id = match self.rows().get(self.selected) {
            Some(Row::Node { id, .. }) => Some(*id),
            _ => None,
        };
        if let Some(b) = self.registry.browser.as_ref() {
            self.status = Some((b.copy_answer(id), Instant::now()));
        }
        true
    }
}
