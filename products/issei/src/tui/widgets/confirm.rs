//! A yes/no dialog, pushed as an overlay.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Padding, Paragraph, Wrap},
};

use super::plain;
use crate::tui::{
    app::{KeyOutcome, View},
    event::UiSender,
    keys::{Key, Table, k, quiet},
    overlay, text,
    theme::Theme,
};

/// What the user answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmOutcome {
    Yes,
    No,
}

impl ConfirmOutcome {
    pub fn is_yes(self) -> bool {
        self == Self::Yes
    }
}

enum OnAnswer<M> {
    /// Call the host's function; post what it returns on the bus.
    Post {
        tx: UiSender<M>,
        f: Box<dyn FnMut(bool) -> Option<M>>,
    },
    /// The shell's own quit prompt: yes quits the loop directly.
    Quit,
}

/// A centred dialog, half the body's width, drawn on the overlay
/// background. `y` answers yes, `n` / Esc no, Enter the highlighted
/// button (`default_no` picks which one starts highlighted), Tab / ←→ /
/// `h` `l` move the highlight. Modal: every other key is swallowed.
///
/// The answer reaches the host as an ordinary `App(M)` message through
/// the bus (built by the callback), so the host handles it in `on_msg`
/// like any engine result.
pub struct Confirm<M> {
    pub title: String,
    pub body: String,
    pub default_no: bool,
    /// The highlighted button once the user moved it; `None` = default.
    highlight_yes: Option<bool>,
    outcome: Option<ConfirmOutcome>,
    on_answer: OnAnswer<M>,
}

impl<M: 'static> Confirm<M> {
    /// Ask; `on_answer(yes)` builds the message to post (or `None`).
    pub fn new(
        title: impl Into<String>,
        body: impl Into<String>,
        default_no: bool,
        tx: UiSender<M>,
        on_answer: impl FnMut(bool) -> Option<M> + 'static,
    ) -> Self {
        Self::with(
            title,
            body,
            default_no,
            OnAnswer::Post {
                tx,
                f: Box::new(on_answer),
            },
        )
    }

    /// Ask; post `on_yes` if the answer is yes, nothing otherwise.
    pub fn posting(
        title: impl Into<String>,
        body: impl Into<String>,
        default_no: bool,
        tx: UiSender<M>,
        on_yes: M,
    ) -> Self {
        let mut msg = Some(on_yes);
        Self::new(title, body, default_no, tx, move |yes| {
            if yes { msg.take() } else { None }
        })
    }

    /// The shell's "quit?" prompt (`RunOpts::confirm_quit`).
    pub(crate) fn quit_prompt() -> Self {
        Self::with(
            "quit",
            "Quit? Running work will be stopped.",
            false,
            OnAnswer::Quit,
        )
    }

    /// The quit prompt with a view's own wording (issei addition).
    pub(crate) fn quit_prompt_with(body: impl Into<String>) -> Self {
        Self::with("quit", body, true, OnAnswer::Quit)
    }

    fn with(
        title: impl Into<String>,
        body: impl Into<String>,
        default_no: bool,
        on_answer: OnAnswer<M>,
    ) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            default_no,
            highlight_yes: None,
            outcome: None,
            on_answer,
        }
    }

    /// The answer, once given.
    pub fn outcome(&self) -> Option<ConfirmOutcome> {
        self.outcome
    }

    fn yes_highlighted(&self) -> bool {
        self.highlight_yes.unwrap_or(!self.default_no)
    }

    /// The answer a key gives, if any (pure: no highlight change).
    pub fn answer_for(&self, key: &KeyEvent) -> Option<ConfirmOutcome> {
        if !plain(key) {
            return None;
        }
        match key.code {
            KeyCode::Char('y' | 'Y') => Some(ConfirmOutcome::Yes),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(ConfirmOutcome::No),
            KeyCode::Enter if self.yes_highlighted() => Some(ConfirmOutcome::Yes),
            KeyCode::Enter => Some(ConfirmOutcome::No),
            _ => None,
        }
    }

    fn rect(&self, area: Rect) -> Rect {
        let w = (area.width / 2).max(24).min(area.width);
        // Borders (2) + padding (2) around the wrapped body.
        let inner_w = (w as usize).saturating_sub(4).max(1);
        let body_h: usize = self
            .body
            .lines()
            .map(|l| text::width(l).div_ceil(inner_w).max(1))
            .sum();
        // Borders, body, a blank line, the buttons.
        let h = (body_h + 4).min(u16::MAX as usize) as u16;
        overlay::centered(area, w, h)
    }
}

impl<M: 'static> View<M> for Confirm<M> {
    fn title(&self) -> &str {
        &self.title
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let r = self.rect(area);
        overlay::clear(f, r, theme);
        let block = Block::bordered()
            .title(format!(" {} ", self.title))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(r);
        f.render_widget(block, r);
        if inner.height == 0 {
            return;
        }
        let body_area = Rect {
            height: inner.height.saturating_sub(2),
            ..inner
        };
        f.render_widget(
            Paragraph::new(self.body.as_str())
                .style(Style::default().fg(theme.fg))
                .wrap(Wrap { trim: false }),
            body_area,
        );
        let on = Style::default()
            .fg(theme.accent)
            .bg(theme.selection)
            .add_modifier(Modifier::BOLD);
        let off = Style::default().fg(theme.muted);
        let yes = self.yes_highlighted();
        let buttons = Line::from(vec![
            Span::styled(" [y]es ", if yes { on } else { off }),
            Span::raw("   "),
            Span::styled(" [n]o ", if yes { off } else { on }),
        ])
        .alignment(Alignment::Center);
        let row = Rect {
            y: inner.bottom() - 1,
            height: 1,
            ..inner
        };
        f.render_widget(buttons, row);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        let Some(answer) = self.answer_for(&key) else {
            if plain(&key)
                && matches!(
                    key.code,
                    KeyCode::Tab
                        | KeyCode::BackTab
                        | KeyCode::Left
                        | KeyCode::Right
                        | KeyCode::Char('h' | 'l')
                )
            {
                self.highlight_yes = Some(!self.yes_highlighted());
            }
            return KeyOutcome::Consumed;
        };
        self.outcome = Some(answer);
        let yes = answer.is_yes();
        match &mut self.on_answer {
            OnAnswer::Quit if yes => KeyOutcome::Quit,
            OnAnswer::Quit => KeyOutcome::Close,
            OnAnswer::Post { tx, f } => {
                if let Some(msg) = f(yes) {
                    tx.app(msg);
                }
                KeyOutcome::Close
            }
        }
    }

    fn keys(&self) -> &'static Table {
        &KEYS
    }
}

const ROWS: &[Key] = &[
    k("y, Y", "yes", "yes"),
    k("n, N, Esc", "no", "no"),
    k("Enter", "choose", "the highlighted answer"),
    quiet(
        "Tab, S-Tab, h, l, Left, Right",
        "move the highlight between yes and no",
    ),
];

/// A question's keys (issei addition).
pub static KEYS: Table = Table {
    here: "popup › confirm",
    parts: &[ROWS],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::event::{EventBus, UiEvent};
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};

    fn k(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn posted(bus: &EventBus<&'static str>) -> Vec<&'static str> {
        bus.rx
            .try_iter()
            .filter_map(|e| match e {
                UiEvent::App(m) => Some(m),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn renders_centred_half_width_on_the_overlay_bg() {
        let bus: EventBus<()> = EventBus::new();
        let mut c = Confirm::posting("delete", "Delete take 3?", true, bus.sender(), ());
        let theme = Theme::default();
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| c.render(f, f.area(), &theme)).unwrap();
        let buf = term.backend().buffer();
        // 40 wide, 5 tall (1 body line): x 20..60, y 9..14.
        assert_eq!(buf[(20, 9)].symbol(), "┌");
        assert_eq!(buf[(59, 9)].symbol(), "┐");
        assert_eq!(buf[(20, 13)].symbol(), "└");
        assert_eq!(buf[(59, 13)].symbol(), "┘");
        assert_eq!(buf[(19, 9)].symbol(), " ");
        assert_eq!(buf[(30, 11)].bg, theme.overlay_bg.unwrap());
        let body: String = (22..58).map(|x| buf[(x, 10)].symbol()).collect();
        assert!(body.starts_with("Delete take 3?"), "{body:?}");
        let buttons: String = (21..59).map(|x| buf[(x, 12)].symbol()).collect();
        assert!(
            buttons.contains("[y]es") && buttons.contains("[n]o"),
            "{buttons:?}"
        );
        // default_no: the "no" button is highlighted.
        let no_x = (21..59).find(|&x| buf[(x, 12)].symbol() == "n").unwrap();
        assert_eq!(buf[(no_x, 12)].bg, theme.selection);
    }

    #[test]
    fn keys_map_to_answers() {
        let bus: EventBus<&'static str> = EventBus::new();
        let mk = |default_no| Confirm::posting("t", "b", default_no, bus.sender(), "yes!");

        let mut c = mk(true);
        assert!(matches!(c.on_key(k(KeyCode::Char('y'))), KeyOutcome::Close));
        assert_eq!(c.outcome(), Some(ConfirmOutcome::Yes));
        assert_eq!(posted(&bus), vec!["yes!"]);

        let mut c = mk(false);
        assert!(matches!(c.on_key(k(KeyCode::Char('n'))), KeyOutcome::Close));
        assert_eq!(c.outcome(), Some(ConfirmOutcome::No));
        assert!(posted(&bus).is_empty());

        let mut c = mk(false);
        c.on_key(k(KeyCode::Esc));
        assert_eq!(c.outcome(), Some(ConfirmOutcome::No));

        // Enter takes the default...
        let mut c = mk(true);
        c.on_key(k(KeyCode::Enter));
        assert_eq!(c.outcome(), Some(ConfirmOutcome::No));
        let mut c = mk(false);
        c.on_key(k(KeyCode::Enter));
        assert_eq!(c.outcome(), Some(ConfirmOutcome::Yes));
        assert_eq!(posted(&bus), vec!["yes!"]);

        // ...or the moved highlight; other keys are swallowed.
        let mut c = mk(true);
        assert!(matches!(c.on_key(k(KeyCode::Tab)), KeyOutcome::Consumed));
        assert!(matches!(
            c.on_key(k(KeyCode::Char('q'))),
            KeyOutcome::Consumed
        ));
        assert_eq!(c.outcome(), None);
        c.on_key(k(KeyCode::Enter));
        assert_eq!(c.outcome(), Some(ConfirmOutcome::Yes));

        // Alt-y is not `y`.
        let c = mk(true);
        assert_eq!(
            c.answer_for(&KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT)),
            None
        );
    }

    #[test]
    fn callback_sees_both_answers() {
        let bus: EventBus<&'static str> = EventBus::new();
        let mut c = Confirm::new("t", "b", true, bus.sender(), |yes| {
            Some(if yes { "kept" } else { "dropped" })
        });
        c.on_key(k(KeyCode::Char('n')));
        assert_eq!(posted(&bus), vec!["dropped"]);
    }

    #[test]
    fn quit_prompt_quits_on_yes() {
        let mut c: Confirm<()> = Confirm::quit_prompt();
        assert!(matches!(c.on_key(k(KeyCode::Char('y'))), KeyOutcome::Quit));
        let mut c: Confirm<()> = Confirm::quit_prompt();
        assert!(matches!(c.on_key(k(KeyCode::Char('n'))), KeyOutcome::Close));
    }
}
