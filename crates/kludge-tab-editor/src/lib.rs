//! The Editor tab — multi-buffer, recursive splits, file-explorer
//! sidebar, workspaces. Phase 1.8 moves
//! `kludge-core/src/tabs/editor.rs` here. Depends on `kludge-buffer`
//! (text widget), `kludge-lsp` (language servers), `kludge-storage`
//! (workspace persistence), and `kludge-tab-api` (Tab trait). Core
//! crate — always built in. Phase 4 layers the debugger UI on top.
