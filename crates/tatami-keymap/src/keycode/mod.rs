//! Hardware keycodes to key names, one table per platform. Both are
//! always compiled (and tested everywhere); a backend picks its own
//! through `Platform::keyname`.

pub mod evdev;
pub mod mac;

pub use mac::keyname_from_keycode;
