//! Wire protocol between the kludge server and its thin terminal
//! clients.
//!
//! kludge runs Emacs-style: one long-lived server process owns the
//! state and the expensive singletons (the database, language servers, the
//! embedding model, agent child processes), and each terminal runs a
//! thin client attached over a Unix socket. Clients get independent
//! views — like Emacs frames — rather than mirrors of one screen.
//!
//! Rendering happens on the server, which is only possible because no
//! tab crate touches the terminal directly: every tab draws into a
//! ratatui `Frame`. The server points that at a [`WireBackend`] and
//! ships the resulting cell diffs to the client, which paints them and
//! forwards input back.
//!
//! Layout:
//! - [`proto`] — the message types and [`proto::PROTOCOL_VERSION`]
//! - [`cell`] — wire form of a ratatui cell (and why it is mirrored)
//! - [`codec`] — length-prefixed framing
//! - [`backend`] — the server-side ratatui backend
//! - [`frame_queue`] — the bounded, coalescing outbound stream
//! - [`glyphs`] — measured glyph widths and [`NormalizingBackend`]

pub mod backend;
pub mod cell;
pub mod codec;
pub mod frame_queue;
pub mod glyphs;
pub mod proto;

pub use backend::WireBackend;
pub use cell::{WireCell, WireColor};
pub use codec::{read_msg, write_msg};
pub use frame_queue::{FrameReceiver, FrameSender, FrameSink, RepaintHandle};
pub use glyphs::{GlyphWidths, NormalizingBackend};
pub use proto::{
    AdoptedFlow, Attach, ClientMsg, ClientOp, ClientSettings, CurlImport, CurlImported, DbOp,
    EnvEdit, EnvEdited, FlowsAdopted, KgIndexStats, ModelStatus, NoteDraft, OpenFileTarget,
    PROTOCOL_VERSION, ServerMsg, ServerStatus, SessionId, SessionInfo, TermCaps, UrlImport,
    UrlImported,
};
