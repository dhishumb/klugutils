//! Protocol parsers for captured traffic. Pure functions over bytes, safe
//! on any input: malformed or truncated data yields `None`/an error
//! value, never a panic, and every buffer is bounded.

pub mod dns;
pub mod http;
pub mod packet;
pub mod reasm;
pub mod tls;
