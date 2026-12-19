//! The one channel between engines and the UI.
//!
//! Engines (capture threads, tokio tasks, the tracing layer) hold a
//! [`UiSender`]; the UI thread owns the [`EventBus`] receiver and drains
//! it once per loop iteration. A plain `std::sync::mpsc` channel is
//! enough: sending never blocks, works from sync and async code alike,
//! and the UI side only ever needs `try_recv`.

use std::{
    fmt::Write as _,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Instant,
};

use crossterm::event::KeyEvent;
use tracing::{
    Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

/// Everything the UI loop reacts to. Terminal input is translated into
/// the first four variants; engines send `Log`, `App` and `Quit`.
pub enum UiEvent<M> {
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
    Tick,
    Log(LogLine),
    App(M),
    Quit,
}

/// One log record, as shown by the log tail and printed by the headless
/// frontend.
#[derive(Clone, Debug)]
pub struct LogLine {
    pub level: tracing::Level,
    pub target: String,
    pub text: String,
    pub at: Instant,
}

impl LogLine {
    pub fn new(level: tracing::Level, target: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            level,
            target: target.into(),
            text: text.into(),
            at: Instant::now(),
        }
    }

    /// `LEVEL target: text`, the headless frontend's line format.
    pub fn to_plain(&self) -> String {
        format!("{:>5} {}: {}", self.level, self.target, self.text)
    }
}

/// The engines' end of the bus. `Send + Clone` (for `M: Send`); sending
/// to a UI that has already exited is silently dropped, so an engine
/// winding down after the user quit never has to care.
/// (issei addition: the second field counts the events waiting on the
/// bus, so an engine can hold back while the UI is behind.)
pub struct UiSender<M>(pub(crate) mpsc::Sender<UiEvent<M>>, Arc<AtomicUsize>);

impl<M> Clone for UiSender<M> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1.clone())
    }
}

impl<M> UiSender<M> {
    /// Post an event; a closed receiver is ignored.
    pub fn send(&self, ev: UiEvent<M>) {
        // The only error is "receiver gone": the UI has exited and
        // nobody is left to show the event to.
        if self.0.send(ev).is_ok() {
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Events posted and not yet taken by the UI. (issei addition.)
    pub fn waiting(&self) -> usize {
        self.1.load(Ordering::Relaxed)
    }

    /// Post an app message (`UiEvent::App`).
    pub fn app(&self, msg: M) {
        self.send(UiEvent::App(msg));
    }

    /// Post a log line (`UiEvent::Log`).
    pub fn log(&self, line: LogLine) {
        self.send(UiEvent::Log(line));
    }

    /// Ask the UI loop to exit (`UiEvent::Quit`).
    pub fn quit(&self) {
        self.send(UiEvent::Quit);
    }
}

/// The UI's end of the bus: the receiver plus a sender to hand out.
pub struct EventBus<M> {
    pub(crate) rx: mpsc::Receiver<UiEvent<M>>,
    pub(crate) tx: mpsc::Sender<UiEvent<M>>,
    /// Events waiting (issei addition).
    pub(crate) waiting: Arc<AtomicUsize>,
}

impl<M> EventBus<M> {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            rx,
            tx,
            waiting: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// A sender for an engine, the tracing layer, or a view.
    pub fn sender(&self) -> UiSender<M> {
        UiSender(self.tx.clone(), self.waiting.clone())
    }

    /// Take the next event without waiting (tests; the headless loop;
    /// the UI loop's drain). (issei addition.)
    pub fn try_recv(&self) -> Option<UiEvent<M>> {
        let ev = self.rx.try_recv().ok()?;
        // Never below zero: an event put straight on `tx` was not
        // counted. Only the receiver takes away, so this cannot race.
        if self.waiting.load(Ordering::Relaxed) > 0 {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        }
        Some(ev)
    }
}

impl<M> Default for EventBus<M> {
    fn default() -> Self {
        Self::new()
    }
}

/// A `tracing_subscriber` layer that forwards every event to the bus as
/// a [`LogLine`].
///
/// Install it instead of a stderr `fmt` layer in both frontends: while
/// the alternate screen is up anything written to stderr lands on top of
/// the frame (and is gone at the next redraw), so log output must reach
/// the screen through the UI's own log tail. The headless frontend
/// prints the same lines to stderr, so one subscriber setup serves both.
///
/// ```no_run
/// use tracing_subscriber::prelude::*;
/// let bus: issei::tui::EventBus<()> = issei::tui::EventBus::new();
/// tracing_subscriber::registry()
///     .with(issei::tui::TuiLogLayer(bus.sender()))
///     .init();
/// ```
pub struct TuiLogLayer<M>(pub UiSender<M>);

impl<M> TuiLogLayer<M> {
    pub fn new(tx: UiSender<M>) -> Self {
        Self(tx)
    }
}

impl<S, M> Layer<S> for TuiLogLayer<M>
where
    S: Subscriber,
    M: Send + 'static,
{
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut fields = Fields::default();
        event.record(&mut fields);
        self.0
            .log(LogLine::new(*meta.level(), meta.target(), fields.finish()));
    }
}

/// Collects an event's `message` plus its other fields as ` k=v`.
#[derive(Default)]
struct Fields {
    message: String,
    rest: String,
}

impl Fields {
    fn finish(self) -> String {
        if self.message.is_empty() {
            self.rest.trim_start().to_string()
        } else {
            self.message + &self.rest
        }
    }
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.rest, " {}={value}", field.name());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.rest, " {}={value:?}", field.name());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    #[test]
    fn sender_ignores_a_closed_receiver() {
        let bus: EventBus<u32> = EventBus::new();
        let tx = bus.sender();
        drop(bus);
        tx.app(1);
        tx.quit();
    }

    #[test]
    fn layer_forwards_events_as_log_lines() {
        let bus: EventBus<()> = EventBus::new();
        let sub = tracing_subscriber::registry().with(TuiLogLayer::new(bus.sender()));
        tracing::subscriber::with_default(sub, || {
            tracing::warn!(target: "sono::capture", device = "mic", n = 3, "dropped frames");
            tracing::info!(path = "/tmp/x");
        });
        let lines: Vec<LogLine> = bus
            .rx
            .try_iter()
            .filter_map(|e| match e {
                UiEvent::Log(l) => Some(l),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].level, tracing::Level::WARN);
        assert_eq!(lines[0].target, "sono::capture");
        assert_eq!(lines[0].text, "dropped frames device=mic n=3");
        assert_eq!(lines[1].text, "path=/tmp/x");
        assert_eq!(
            lines[0].to_plain(),
            " WARN sono::capture: dropped frames device=mic n=3"
        );
    }
}
