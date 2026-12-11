use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use yoink_core::generator::{self, Format, Spec};

#[derive(Debug, Clone)]
pub struct GeneratorState {
    pub spec: Spec,
    pub current: String,
    pub status: Option<String>,
}

impl GeneratorState {
    pub fn new() -> Self {
        let spec = Spec::default();
        let current = generator::generate(spec);
        Self {
            spec,
            current,
            status: None,
        }
    }

    pub fn regenerate(&mut self) {
        self.current = generator::generate(self.spec);
    }

    pub fn inc_length(&mut self) {
        if self.spec.length < 128 {
            self.spec.length += 1;
            self.regenerate();
        }
    }

    pub fn dec_length(&mut self) {
        if self.spec.length > 4 {
            self.spec.length -= 1;
            self.regenerate();
        }
    }

    pub fn toggle_lower(&mut self) {
        self.spec.lower = !self.spec.lower;
        self.regenerate();
    }

    pub fn toggle_upper(&mut self) {
        self.spec.upper = !self.spec.upper;
        self.regenerate();
    }

    pub fn toggle_digits(&mut self) {
        self.spec.digits = !self.spec.digits;
        self.regenerate();
    }

    pub fn toggle_symbols(&mut self) {
        self.spec.symbols = !self.spec.symbols;
        self.regenerate();
    }

    pub fn cycle_format(&mut self) {
        self.spec.format = self.spec.format.cycle_next();
        self.regenerate();
    }
}

impl Default for GeneratorState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn render(f: &mut Frame, area: Rect, state: &GeneratorState, page: usize) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(area);

    let header = Paragraph::new("secret generator")
        .alignment(Alignment::Center)
        .style(
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        );
    f.render_widget(header, chunks[0]);

    let pw = Paragraph::new(state.current.as_str())
        .alignment(Alignment::Center)
        .block(Block::default().borders(Borders::ALL).title(" generated "))
        .style(
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );
    f.render_widget(pw, chunks[1]);

    let format_line = Paragraph::new(Line::from(vec![
        Span::styled("format: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            state.spec.format.label(),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("   (Tab to cycle)", Style::default().fg(Color::DarkGray)),
    ]))
    .alignment(Alignment::Center);
    f.render_widget(format_line, chunks[2]);

    let len = Paragraph::new(format!("length: {}   (- / + to change)", state.spec.length))
        .alignment(Alignment::Center);
    f.render_widget(len, chunks[3]);

    if state.spec.format == Format::Password {
        let classes = Line::from(vec![
            toggle_span("l", "lower", state.spec.lower),
            Span::raw("  "),
            toggle_span("u", "UPPER", state.spec.upper),
            Span::raw("  "),
            toggle_span("d", "digits", state.spec.digits),
            Span::raw("  "),
            toggle_span("s", "symbols", state.spec.symbols),
        ]);
        let classes_p = Paragraph::new(classes).alignment(Alignment::Center);
        f.render_widget(classes_p, chunks[4]);
    } else {
        let note = Paragraph::new("(character classes only apply to password format)")
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::DarkGray));
        f.render_widget(note, chunks[4]);
    }

    let bits = generator::entropy_bits(state.spec);
    let entropy = Paragraph::new(format!("~{bits:.0} bits of entropy"))
        .alignment(Alignment::Center)
        .style(Style::default().fg(Color::DarkGray));
    f.render_widget(entropy, chunks[5]);

    let help = crate::keys::footer(
        crate::keys::Scope::Generator,
        chunks[6].width as usize,
        page,
        state.status.as_deref(),
    );
    let footer = Paragraph::new(help).style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, chunks[6]);
}

fn toggle_span(key: &'static str, label: &'static str, on: bool) -> Span<'static> {
    let color = if on { Color::Green } else { Color::DarkGray };
    Span::styled(format!("[{key}] {label}"), Style::default().fg(color))
}
