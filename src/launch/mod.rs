//! Launching a set of apps together (plan, pre-flight, orchestrator).

/// Something that happened in a running launch set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEvent {
    Placeholder,
}
