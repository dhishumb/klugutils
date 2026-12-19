//! # earwig-core
//!
//! The earwig SDK: find processes listening on local ports, attach to one
//! (or launch one), and get its connections and logs as an event stream
//! and as sortable, filterable tables. No UI, no async runtime, no global
//! state: each [`Session`] owns its threads, and several can run at once.
//!
//! ```no_run
//! use earwig_core::{list_listeners, Session, Event, Query, LogColumn, SortDir};
//!
//! let listeners = list_listeners()?;
//! let target = &listeners[0];
//! let session = Session::attach(target.pid)?;
//! let events = session.subscribe();
//! for env in events.iter().take(20) {
//!     match env.event {
//!         Event::Connection(c) => println!("{} {:?}", c.host_or_ip(), c.state),
//!         Event::Log(l) => println!("{} {}", l.level.as_str(), l.message),
//!         _ => {}
//!     }
//! }
//! // Or query the stored state:
//! let errors_first = session.logs(&Query::default().sorted(LogColumn::Level, SortDir::Desc));
//! # Ok::<(), earwig_core::Error>(())
//! ```
//!
//! The same events serialize as the newline-delimited JSON that
//! `earwig stream <pid>` prints; see [`event`] for the schema.
//!
//! Cargo feature `pcap` turns on packet capture (libpcap): the Traffic
//! events ([`Flow`]), HTTP/1.x decoding, and hostnames from TLS SNI and
//! sniffed DNS. Without it the crate never links libpcap, and everything
//! else works the same. Capture also needs read access to `/dev/bpf*`,
//! which [`install`] sets up once (see [`capabilities`]).

pub mod aws_ranges;
pub mod caps;
// Driven by the live capture loop, which only exists with `pcap`.
#[cfg_attr(not(feature = "pcap"), allow(dead_code))]
mod capture;
mod dns;
pub mod error;
pub mod event;
pub mod install;
mod listeners;
pub mod logparse;
pub mod model;
pub mod net;
pub mod parse;
pub mod platform;
pub mod services;
mod session;
pub mod table;

pub use caps::{Capabilities, CaptureCheck, Feature, FeatureStatus, Mode, capabilities};
pub use error::{Error, Result};
pub use event::{Envelope, Event, ExitInfo, Notice, NoticeLevel, SCHEMA_VERSION, SessionInfo};
pub use listeners::list_listeners;
pub use model::*;
pub use session::{Session, SessionOptions, UnifiedLog, is_log_like};
pub use table::{ConnColumn, FlowColumn, LogColumn, Query, SortDir, SortKey, TableData, Tabular};
