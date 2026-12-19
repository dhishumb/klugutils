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
//! Cargo feature `pcap` is reserved for packet capture (a later phase);
//! without it the crate never links libpcap.

pub mod caps;
mod dns;
pub mod error;
pub mod event;
mod listeners;
pub mod logparse;
pub mod model;
pub mod parse;
pub mod platform;
pub mod services;
mod session;
pub mod table;

pub use caps::{Capabilities, Feature, FeatureStatus, Mode, capabilities};
pub use error::{Error, Result};
pub use event::{Envelope, Event, ExitInfo, Notice, NoticeLevel, SCHEMA_VERSION, SessionInfo};
pub use listeners::list_listeners;
pub use model::*;
pub use session::{Session, SessionOptions, UnifiedLog, is_log_like};
pub use table::{ConnColumn, LogColumn, Query, SortDir, SortKey, TableData, Tabular};
