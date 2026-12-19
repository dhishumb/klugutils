//! # earwig-ui
//!
//! egui widgets that draw `earwig-core` data. Embed the whole thing
//! ([`ListenerPicker`] + [`SessionView`]) or just the [`TableView`].
//!
//! Built against egui 0.36, the version Pluck uses.

pub mod table;
pub mod views;

pub use table::{TableStyle, TableView};
pub use views::{
    ListenerPicker, PickerAction, SessionView, Tab, capabilities_line, capture_banner,
    connections_table, flow_details, flows_table, level_color, logs_table, placeholder,
};
