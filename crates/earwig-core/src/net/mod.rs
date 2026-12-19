//! Protocol parsers for captured traffic. Pure functions over bytes, safe
//! on any input: malformed or truncated data yields `None`/an error
//! value, never a panic, and every buffer is bounded.

pub mod dns;
pub mod grpc;
pub mod h2;
pub mod hpack;
pub mod http;
pub mod packet;
pub mod protobuf;
pub mod reasm;
pub mod tls;
