//! `klug update`: see [`crate::setup`], which it shares with `klug setup`
//! (pull, release check, migrate what is still in its old folder, install
//! and upgrade, status, verify). Here: how far the checkout is behind.

use crate::Ctx;
use crate::live::git;

/// How far HEAD is behind its upstream (else `origin/HEAD`), from the local
/// remote-tracking ref: (ref, commits). None when there is no such ref.
pub fn behind(ctx: &Ctx) -> Option<(String, u64)> {
    for r in ["@{upstream}", "origin/HEAD"] {
        let Ok(name) = git(ctx, &["rev-parse", "--abbrev-ref", r]) else {
            continue;
        };
        if let Ok(n) = git(ctx, &["rev-list", "--count", &format!("HEAD..{r}")]) {
            return n.parse().ok().map(|n| (name, n));
        }
    }
    None
}
