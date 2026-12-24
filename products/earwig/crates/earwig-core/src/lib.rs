//! # earwig-core
//!
//! The earwig SDK: find processes listening on local ports, attach to one
//! (or launch one), and get its connections, traffic, logs, CPU profile
//! and heap as an event stream and as sortable, filterable tables. No UI,
//! no async runtime, no global state: each [`Session`] owns its threads
//! (and any helper tool it runs), and several can run at once.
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
//! Profiling is on demand ([`Session::start_profile`],
//! [`Session::start_heap_polling`], [`Session::check_leaks`],
//! [`Session::collect_alloc_sites`]) and arrives as
//! [`Event::ProfileSample`], [`Event::HeapSnapshot`], [`Event::Leaks`] and
//! [`Event::AllocSites`]; [`profile`] explains what is measured and how
//! (sampling, not tracing). A whole session saves to one file with
//! [`Session::export_to`] and reopens with [`Session::load`] ([`export`]).
//!
//! ```no_run
//! use std::time::Duration;
//! use earwig_core::{FuncColumn, ProfileRequest, Query, Session, SortDir};
//!
//! let session = Session::attach(4242)?;
//! session.start_profile(ProfileRequest {
//!     duration: Duration::from_secs(3),
//!     ..Default::default()
//! })?;
//! std::thread::sleep(Duration::from_secs(8)); // or wait for Event::ProfileSample
//! for f in session
//!     .functions(&Query::default().sorted(FuncColumn::SelfTime, SortDir::Desc))
//!     .iter()
//!     .take(10)
//! {
//!     println!("{:5.1}% {} ({:?})", f.self_pct(), f.function, f.namespace);
//! }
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
//!
//! Without capture, a session still shows what a process is
//! ([`Session::overview`], [`overview`]: its launch, output targets,
//! resources, runtime and project), turns the app's access-log lines into
//! request rows, can relay incoming requests through an inbound tap that
//! decodes them in full ([`Session::start_tap`]), and can restart a
//! program under earwig to read its output ([`Session::restart`],
//! [`restart`]).

mod accesslog;
pub mod admin;
pub mod aging;
pub mod aws;
pub mod aws_ranges;
pub mod body;
pub mod caps;
pub mod capture_helper;
pub mod config;
pub mod datadir;
// Driven by the live capture loop, which only exists with `pcap`.
#[cfg_attr(not(feature = "pcap"), allow(dead_code))]
mod capture;
mod decode;
mod dns;
pub mod error;
pub mod event;
pub mod export;
pub mod inproc;
pub mod inspect;
pub mod install;
mod listeners;
pub mod login_env;
pub mod logparse;
pub mod model;
pub mod net;
pub mod overview;
pub mod own_deps;
pub mod parse;
pub mod platform;
pub mod profile;
pub mod proxy;
pub mod redact;
pub mod restart;
pub mod services;
mod session;
pub mod start;
pub mod summary;
pub mod table;
mod tap;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod soak_tests;

pub use caps::{
    Capabilities, CaptureCheck, Feature, FeatureStatus, Mode, ProfileTools, capabilities,
};
pub use error::{Error, Result};
pub use event::{
    Envelope, Event, ExitInfo, InProcessStatus, Notice, NoticeLevel, ProbeState, ProbeStatus,
    ProxyStatus, SCHEMA_VERSION, SessionInfo, TapStatus,
};
pub use export::{EXPORT_FORMAT, SessionExport};
pub use inproc::InProcessOptions;
pub use inspect::process_overview;
pub use listeners::{
    AppCategory, AppInfo, AppRuntime, ListenerScanner, ProcessFacts, ProjectNaming, list_listeners,
};
pub use model::*;
pub use overview::{
    CodeSection, EnvVar, ProcBrief, ProcessOverview, ResourceSample, RuntimeKind, StdStream,
    StreamKind,
};
pub use profile::{ProfileRequest, Runtime};
pub use restart::{RestartOptions, RestartPlan};
pub use session::{
    ProfileOptions, ProfileStatus, Recorded, Session, SessionOptions, SharedProxyOptions,
    UnifiedLog, is_log_like, restart_plan_for, restart_process,
};
pub use table::{
    AllocColumn, ConnColumn, FlowColumn, FuncColumn, HeapTypeColumn, LogColumn, ModuleColumn,
    Query, SortDir, SortKey, TableData, Tabular,
};
