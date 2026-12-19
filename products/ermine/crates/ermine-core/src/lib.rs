//! Engine-agnostic brain of Ermine: everything qutebrowser does above the web engine.
//!
//! Nothing in this crate may touch a window, a web view, a file or a socket. It is driven by
//! plain values (key events, command strings, config) and produces events for the shell.
//!
//! Most modules are ports of qutebrowser modules and carry their ported tests: key
//! sequences ([`keys`]), the binding trie ([`keyparser`]), modes ([`modeman`]), command
//! specs and parsing ([`command`], [`commands`], [`runner`], [`split`]), settings and the
//! layered config ([`settings`], [`config`]), hints ([`hints`]), completion
//! ([`completion`]). Ermine's own additions follow the same rule: the pane model
//! ([`panes`]), which background panes give their memory back ([`discard`]), bookmark
//! folders ([`urlmarks`]) and their picker ([`bookmark_jump`]), the keyhint sheet
//! ([`keyhint`]), the `:keys` list in the layout all klugutils products share ([`help`]),
//! the editor choice ([`editor`]), `--check-config` ([`check`]), the JSON and Markdown viewers ([`viewer`]),
//! the names 1.0.0 removed ([`removed`]), every setting at its default for
//! `config.example.toml` ([`reference`]), the bundled script that runs only while it is
//! used ([`ondemand`]), the settings accepted without effect
//! ([`support`]), the tab focus stack ([`focusstack`]), URL arithmetic ([`navigate`]), the
//! external file picker's command ([`fileselect`]), the Chromium update comparison
//! ([`chromium`]), which sites' data is forgotten when ([`retention`]), the tracking
//! parameters taken out of navigations ([`urlclean`]), the colour themes ([`themes`]) and
//! the phishing and malware checks ([`safety`]), the fingerprinting levels
//! ([`fingerprint`]), saved logins without their passwords ([`passwords`]) and what the
//! log may say about a URL ([`redact`]) and how long it keeps a line ([`logtrim`]), and the
//! search results read off a page loaded out of sight ([`serp`]) and the start without a
//! window that serves them ([`hidden`]), and the watch that keeps Chromium's message pump
//! going and says when the engine stands still ([`pumpwatch`]).
//! The browser (`crates/ermine-app`) owns all I/O and turns the values and events
//! returned here into CEF calls.
//!
//! The developer documentation starts at `docs/dev/README.md`; `docs/dev/ARCHITECTURE.md`
//! describes how this crate and the shell fit together.

pub mod aging;
pub mod bookmark_jump;
pub mod check;
pub mod chromium;
pub mod command;
pub mod commands;
pub mod completion;
pub mod config;
pub mod defaults;
pub mod discard;
pub mod docs;
pub mod editor;
pub mod fileselect;
pub mod fingerprint;
pub mod focusstack;
pub mod help;
pub mod hidden;
pub mod hints;
pub mod keyhint;
pub mod keyparser;
pub mod keys;
pub mod keytopics;
pub mod logtrim;
pub mod markdown;
pub mod modeman;
pub mod navigate;
pub mod ondemand;
pub mod panes;
pub mod passwords;
pub mod permissions;
pub mod pumpwatch;
pub mod redact;
pub mod reference;
pub mod removed;
pub mod retention;
pub mod runner;
pub mod safety;
pub mod search;
pub mod serp;
pub mod settings;
pub mod split;
pub mod support;
pub mod themes;
pub mod urlclean;
pub mod urlmarks;
pub mod urlmatch;
pub mod viewer;
