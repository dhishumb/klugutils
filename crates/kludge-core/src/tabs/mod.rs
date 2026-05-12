//! Tab implementations live as submodules of this module today
//! (`db`, `editor`, `files`, `git`, `http`). Later Phase-1 steps lift
//! each into its own workspace crate (`kludge-tab-*`). The shared
//! Tab-API types (`Tab` trait, `TabAction`, `ChatContext`,
//! `Attachment`, `HelpSection`, `TabRole`) already moved to the
//! `kludge-tab-api` crate; this module just re-exports them so every
//! existing `crate::tabs::Tab` import keeps resolving while the
//! migration proceeds.

// `TabRole` not re-exported here on purpose — only the app shell (and,
// later, tab impls overriding `Tab::role()`) needs it, and it's
// already a one-import-line away via `kludge_tab_api::TabRole`.
pub use kludge_tab_api::{Attachment, ChatContext, HelpSection, Tab, TabAction};

pub mod db;
pub mod editor;
pub mod files;
pub mod git;
pub mod http;
