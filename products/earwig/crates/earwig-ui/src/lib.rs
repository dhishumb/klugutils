//! # earwig-ui
//!
//! egui widgets that draw `earwig-core` data. Embed the whole thing
//! ([`ListenerPicker`] + [`SessionView`]) or the parts: [`TableView`]
//! over any `Tabular` row type, the [`ProfileView`] tab, the
//! [`FlameGraph`] widget, the [`AwsView`] tab.
//!
//! Built against egui 0.36, the version Pluck uses. Every glyph the
//! widgets draw is in egui's default fonts (`tests/glyphs.rs` checks), and
//! colours follow the theme ([`Tone`]).

pub mod actions;
pub mod aws;
pub mod badge;
pub mod console;
pub mod copy;
pub mod detail;
pub mod helpview;
pub mod hint;
pub mod keys;
pub mod lead;
pub mod overview;
pub mod picker;
pub mod profile;
pub mod runbox;
pub mod settings;
pub mod shell_proxy;
pub mod side;
pub mod table;
pub mod theme;
pub mod topbar;
pub mod views;

pub use actions::SessionAction;
pub use aws::{AwsView, aws_table};
pub use badge::{badge, dot, method_tone, session_tab, status_tone};
pub use console::ConsoleView;
pub use lead::{Gap, GapKind};
pub use overview::OverviewView;
pub use picker::{ListenerPicker, PickerAction, category_hue, runtime_hue};
pub use profile::{
    FlameGraph, ProfileTab, ProfileView, alloc_sites_table, functions_table, heap_types_table,
    modules_table,
};
pub use runbox::{FolderChoice, RunBefore, RunBox, RunMemory};
pub use shell_proxy::{
    ShellIntegration, ShellProxyAction, ShellProxyPanel, ShellProxyState, shell_proxy_panel,
    shell_proxy_status,
};
pub use side::{SideSection, side_section};
pub use table::{BadgeFn, TableStyle, TableView, one_line};
pub use theme::{Hue, Tone};
pub use views::{
    SessionView, Tab, capabilities_line, capture_banner, connections_table, expand_tilde,
    flow_details, flows_table, level_tone, logs_table, placeholder, proxy_line,
};
