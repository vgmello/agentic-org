//! The observability facade (doc-115): what the product emits, never how it is exported.
//!
//! An office calls [`emit`]; once [`install_stderr_lines`] ran, each event becomes one strict
//! `diag.v1` JSON line on stderr. The host passes each stderr line of an office to
//! [`relay_line`], which re-emits valid events as `org.event` tracing events for whatever
//! subscriber the host installed (none: a no-op). [`office_spawn`] opens the host's spawn span.
//!
//! shortcut: office events reach the host as stderr lines; logs only; a writer on the
//! office's fd 2 can forge events for that office only; upgrade to the Batch C telemetry FD,
//! call sites unchanged.

#![forbid(unsafe_code)]

mod line;

pub use line::{install_stderr_lines, relay_line};

/// The tracing target of every relayed event; exporters keep only `org.*` targets.
pub const EVENT_TARGET: &str = "org.event";

/// The fixed set of office events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    SessionStart,
    SessionStartFailed,
    SessionReap,
    TurnStallSuspected,
    TurnStalled,
    WakeHoldBegin,
    WakeHoldEnd,
    AdmissionRefused,
}

impl Event {
    const ALL: [Self; 8] = [
        Self::SessionStart,
        Self::SessionStartFailed,
        Self::SessionReap,
        Self::TurnStallSuspected,
        Self::TurnStalled,
        Self::WakeHoldBegin,
        Self::WakeHoldEnd,
        Self::AdmissionRefused,
    ];

    /// The event's wire name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SessionStart => "session.start",
            Self::SessionStartFailed => "session.start_failed",
            Self::SessionReap => "session.reap",
            Self::TurnStallSuspected => "turn.stall_suspected",
            Self::TurnStalled => "turn.stalled",
            Self::WakeHoldBegin => "wake.hold_begin",
            Self::WakeHoldEnd => "wake.hold_end",
            Self::AdmissionRefused => "admission.refused",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }
}

/// Emits `event` for member `member_id` (and its session, when known). `reason` is a fixed
/// word, never free text. Without [`install_stderr_lines`] this does nothing.
pub fn emit(event: Event, member_id: &str, session_id: Option<&str>, reason: &'static str) {
    line::send(event, member_id, session_id, reason);
}

/// Opens the host's `office.spawn` span for `office_id`; it ends when dropped. A no-op until
/// the host installs a tracer provider.
pub fn office_spawn(office_id: &str) -> opentelemetry::global::BoxedSpan {
    use opentelemetry::trace::{Span, Tracer};
    let mut span = opentelemetry::global::tracer("org.host").start("office.spawn");
    span.set_attribute(opentelemetry::KeyValue::new(
        "office.id",
        office_id.to_owned(),
    ));
    span
}
