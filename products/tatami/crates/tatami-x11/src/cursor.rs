//! The mouse pointer's shapes. Left to the server, the root window's
//! pointer is its own default (an X on Xvfb; on Xorg 21 under 1.7.2 no
//! pointer showed at all), and the window manager is the client that sets
//! a real one: dwm puts the arrow on the root at start, and so do we.
//! Clients set their own over their windows; our sheet, pill and outline
//! have none and show the root's.
//!
//! The shapes come from the core "cursor" font every X server carries
//! (no Xcursor theme: x11rb's `cursor` feature would need the `xcursor`
//! crate, and builds are offline against the locked crates). A failure
//! is logged and costs only the pointer's shape: the session goes on.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, Cursor, Window};

use crate::wm::XResult;

/// Glyphs of the cursor font (`X11/cursorfont.h`); each one's mask is
/// the next glyph.
const LEFT_PTR: u16 = 68;
const FLEUR: u16 = 52;
const SIZING: u16 = 120;

/// The pointers the leader drag shows (`NONE` when one could not be
/// made: the pointer then keeps the shape it had).
#[derive(Clone, Copy, Default)]
pub(crate) struct Cursors {
    pub moving: Cursor,
    pub resizing: Cursor,
}

/// The arrow on `root`, and the drag pointers. Called on every start of
/// the daemon, which includes the `exec` of a hot swap.
pub(crate) fn set_up(conn: &impl Connection, root: Window) -> Cursors {
    let made = (|| -> XResult<Cursors> {
        let font = conn.generate_id()?;
        conn.open_font(font, b"cursor")?.check()?;
        let glyph = |shape: u16| -> XResult<Cursor> {
            let c = conn.generate_id()?;
            // Black on white, as XCreateFontCursor makes them.
            conn.create_glyph_cursor(c, font, font, shape, shape + 1, 0, 0, 0, !0, !0, !0)?
                .check()?;
            Ok(c)
        };
        let arrow = glyph(LEFT_PTR);
        let cursors = Cursors {
            moving: glyph(FLEUR).unwrap_or_default(),
            resizing: glyph(SIZING).unwrap_or_default(),
        };
        let _ = conn.close_font(font);
        let arrow = arrow?;
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().cursor(arrow))?
            .check()?;
        // The root holds on to it; the id is not needed again.
        let _ = conn.free_cursor(arrow);
        Ok(cursors)
    })();
    made.unwrap_or_else(|e| {
        tracing::warn!("x11: no pointer shape set on the root window: {e}");
        Cursors::default()
    })
}
