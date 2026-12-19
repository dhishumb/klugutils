//! # earwig-ui
//!
//! egui widgets that draw `earwig-core` data. Embed the whole thing
//! ([`ListenerPicker`] + [`SessionView`]) or the parts: [`TableView`]
//! over any `Tabular` row type, the [`ProfileView`] tab, the
//! [`FlameGraph`] widget.
//!
//! Built against egui 0.36, the version Pluck uses.

pub mod profile;
pub mod table;
pub mod views;

pub use profile::{
    FlameGraph, ProfileTab, ProfileView, alloc_sites_table, functions_table, heap_types_table,
    modules_table,
};
pub use table::{TableStyle, TableView};
pub use views::{
    ListenerPicker, PickerAction, SessionView, Tab, capabilities_line, capture_banner,
    connections_table, flow_details, flows_table, level_color, logs_table, placeholder, proxy_line,
};
