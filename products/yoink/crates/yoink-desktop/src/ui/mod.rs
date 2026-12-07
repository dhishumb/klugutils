pub mod detail;
pub mod first_run;
pub mod generator;
pub mod help;
pub mod list;
pub mod settings;
pub mod unlock;

use ratatui::style::{Color, Modifier, Style};

pub fn title_style() -> Style {
    Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::BOLD)
}

pub fn highlight_style() -> Style {
    Style::default()
        .bg(Color::DarkGray)
        .add_modifier(Modifier::BOLD)
}

pub fn muted_style() -> Style {
    Style::default().fg(Color::DarkGray)
}
