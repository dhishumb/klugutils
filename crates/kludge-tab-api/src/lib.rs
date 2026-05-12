//! Public API every kludge tab implements + the types they pass back
//! to the app shell. Phase 1.3 moves the contents of
//! `kludge-core/src/tabs/mod.rs` (`Tab` trait, `TabAction`,
//! `ChatContext`, `Attachment`, `HelpSection`) into this crate and
//! adds the `TabRole` enum used by the shell to route
//! `TabAction::OpenInEditorTab` without a hardcoded index.
