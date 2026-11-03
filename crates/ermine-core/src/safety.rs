//! Phishing and malware warnings (`content.safety.*`): the decisions, as pure functions
//! over strings. The shell owns the downloads, the caches, the page scripts and the
//! warning page; everything here runs without I/O and is unit-tested and fuzzed.
//!
//! - [`lists`]: known-bad hosts and URLs from block lists (malware-filter's phishing and
//!   URLhaus lists by default), held as sorted 64-bit hashes.
//! - [`lookalike`]: a registrable domain that imitates a well-known or often visited one
//!   (Unicode confusables, mixed scripts, one typo).
//! - [`signin`]: a page dressed as Microsoft's sign-in on a host that is not Microsoft's.
//! - [`clickfix`]: text a page copies to the clipboard that is a command for the Run box or
//!   a terminal ("paste this to prove you are human").

pub mod clickfix;
pub mod lists;
pub mod lookalike;
pub mod signin;

/// What a warning is about, as the warning page, `ermine://security`, the log and the
/// `security.warning` RPC event name it. Also the key of a "Continue once" exemption.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The host or URL is on a block list.
    List,
    /// The domain imitates another one.
    Lookalike,
    /// The page imitates Microsoft's sign-in.
    Signin,
    /// The page copied a command to the clipboard.
    Clipboard,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::List => "list",
            Kind::Lookalike => "lookalike",
            Kind::Signin => "signin",
            Kind::Clipboard => "clipboard",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "list" => Kind::List,
            "lookalike" => Kind::Lookalike,
            "signin" => Kind::Signin,
            "clipboard" => Kind::Clipboard,
            _ => return None,
        })
    }
}

/// `host` is `domain` or under it, on dot boundaries (`notgithub.com` is not under
/// `github.com`). Both lowercase.
pub fn within(host: &str, domain: &str) -> bool {
    crate::retention::within(host, domain)
}
