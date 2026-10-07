//! The preset table - **the overlay point**.
//!
//! This file is the only place a deployment's token presets live. The
//! home build ships the two neutral entries below, which between them
//! exercise every code path of the engine (`lib.rs`). A private clone
//! replaces this one file with its own table and keeps that copy out of
//! the shared history (its own stash / patch); nothing else changes.
//!
//! Rules an overlay must keep (the crate's tests check them, so a
//! broken overlay fails `cargo test -p kludge-oauth`):
//!
//! - `name` is ASCII, non-empty and unique (any case): it is what a
//!   request stores (`kludge:oauth_preset` in a `.bru` export) and what
//!   the HTTP tab draws.
//! - `key_prefix` is ASCII uppercase letters, digits and `_`, non-empty
//!   and unique: the profile keys are `<PREFIX>_OAUTH_URL`, ...
//! - `default_url` / `default_host` / `default_token_path` /
//!   `default_scope` hold no secret: they are compiled in.
//! - `extra_fields` names are the token endpoint's body fields; a
//!   `Field::Profile(suffix)` reads `<PREFIX>_OAUTH_<suffix>`.
//!
//! Policy (which keys are required, defaults, payload shape, TTL) lives
//! only here and in `lib.rs`; the HTTP tab holds none of it.

use crate::{Field, Grant, Payload, Preset};

/// Every preset the HTTP tab offers, in display order.
pub static PRESETS: &[Preset] = &[
    // A client-credentials token (the usual service-to-service JWT).
    // No defaults but the token path, so `JWT_OAUTH_HOST` alone (plus
    // the client) is enough.
    Preset {
        name: "JWT",
        key_prefix: "JWT",
        grant: Grant::ClientCredentials,
        default_url: None,
        default_host: None,
        default_token_path: Some("/oauth/token"),
        default_scope: None,
        payload: Payload::Form,
        extra_fields: &[],
        fallback_ttl_secs: 3600,
    },
    // A resource-owner password token: needs a user and a password; the
    // client secret is optional (public clients have none). A default
    // scope and an optional extra body field (`PWD_OAUTH_AUDIENCE`).
    Preset {
        name: "Password",
        key_prefix: "PWD",
        grant: Grant::Password,
        default_url: None,
        default_host: None,
        default_token_path: None,
        default_scope: Some("openid"),
        payload: Payload::Form,
        extra_fields: &[("audience", Field::Profile("AUDIENCE"))],
        fallback_ttl_secs: 900,
    },
];
