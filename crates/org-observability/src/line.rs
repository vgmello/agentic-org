//! `diag.v1` lines: written by the office without waiting, checked strictly by the host.

use std::io::Write;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::OnceLock;
use std::thread;

use serde::{Deserialize, Serialize};

use crate::{Event, EVENT_TARGET};

/// The longest line the host relays, newline excluded.
const MAX_LINE: usize = 512;
/// Lines the office queues before it drops new ones.
const QUEUE: usize = 256;
const PREFIX: &[u8] = br#"{"diag":"v1","#;

static SINK: OnceLock<SyncSender<String>> = OnceLock::new();

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Diag<'a> {
    diag: &'a str,
    event: &'a str,
    #[serde(rename = "member.id")]
    member_id: &'a str,
    #[serde(
        rename = "session.id",
        skip_serializing_if = "Option::is_none",
        default
    )]
    session_id: Option<&'a str>,
    reason: &'a str,
}

/// Starts the office's one `diag-out` thread; [`crate::emit`] then queues lines to it. Idempotent.
/// If the thread can't start, events are dropped.
pub fn install_stderr_lines() {
    SINK.get_or_init(|| {
        let (tx, rx) = sync_channel::<String>(QUEUE);
        let _ = thread::Builder::new()
            .name("diag-out".into())
            .spawn(move || {
                for line in rx {
                    let _ = writeln!(std::io::stderr().lock(), "{line}");
                }
            });
        tx
    });
}

pub(crate) fn send(event: Event, member_id: &str, session_id: Option<&str>, reason: &str) {
    let Some(tx) = SINK.get() else { return };
    let diag = Diag {
        diag: "v1",
        event: event.name(),
        member_id,
        session_id,
        reason,
    };
    if let Ok(line) = serde_json::to_string(&diag) {
        let _ = tx.try_send(line);
    }
}

/// Relays one stderr line of office `office_id` (newline excluded) as an `org.event` tracing
/// event if, and only if, it is a valid `diag.v1` line: a known event, bounded IDs and reason.
pub fn relay_line(office_id: &str, line: &[u8]) {
    if line.len() > MAX_LINE || !line.starts_with(PREFIX) || !is_id(office_id) {
        return;
    }
    let Ok(diag) = serde_json::from_slice::<Diag<'_>>(line) else {
        return;
    };
    let Some(event) = Event::from_name(diag.event) else {
        return;
    };
    if diag.diag != "v1"
        || !is_id(diag.member_id)
        || !is_id(diag.reason)
        || !diag.session_id.is_none_or(is_id)
    {
        return;
    }
    tracing::info!(
        target: EVENT_TARGET,
        event = event.name(),
        office.id = office_id,
        member.id = diag.member_id,
        session.id = diag.session_id,
        reason = diag.reason,
    );
}

fn is_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
