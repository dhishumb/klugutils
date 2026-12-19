//! # earwig-ui
//!
//! egui widgets that draw `earwig-core` data. Embed the whole thing
//! ([`ListenerPicker`] + [`SessionView`]) or the parts: [`TableView`]
//! over any `Tabular` row type, the [`ProfileView`] tab, the
//! [`FlameGraph`] widget.
//!
//! Built against egui 0.36, the version Pluck uses. Every glyph the
//! widgets draw is in egui's default fonts (`tests/glyphs.rs` checks), and
//! colours follow the theme ([`Tone`]).

pub mod profile;
pub mod shell_proxy;
pub mod table;
pub mod theme;
pub mod views;

pub use profile::{
    FlameGraph, ProfileTab, ProfileView, alloc_sites_table, functions_table, heap_types_table,
    modules_table,
};
pub use shell_proxy::{ShellProxyAction, ShellProxyPanel, ShellProxyState, shell_proxy_panel};
pub use table::{TableStyle, TableView, one_line};
pub use theme::Tone;
pub use views::{
    ListenerPicker, PickerAction, SessionView, Tab, capabilities_line, capture_banner,
    connections_table, expand_tilde, flow_details, flows_table, level_tone, logs_table,
    placeholder, proxy_line,
};
