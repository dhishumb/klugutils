// ply-term: our own VT/ANSI emulator.
//
// We use the `vte` crate purely as an ANSI state machine — it tokenizes bytes
// into VT semantic events. Every behavior (cell grid, cursor, modes,
// alt-screen, scrollback, wide-character handling) is implemented here in
// ply code.

mod cell;
mod color;
mod cursor;
mod grid;
mod links;
mod mode;
mod term;

pub use cell::{Cell, Flags, UnderlineStyle};
pub use color::{Color, NamedColor};
pub use cursor::{CursorShape, CursorStyle};
pub use grid::Grid;
pub use mode::TermMode;
pub use term::{FinishedCommand, KittyFormat, KittyImage, Notice, SCROLLBACK_ROWS, Term};

pub use term::MouseMode;
