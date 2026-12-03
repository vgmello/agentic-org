//! Ordered runtime stdin output over a nonblocking pipe (`TASK-333.88`).
//!
//! A line larger than the pipe buffer is written across loop passes: the pump keeps the
//! unwritten tail and retries as the runtime drains. Markers queued behind a line (a mid-turn
//! delivery, the carry-over's opening turn) settle only once every byte before them is written.

use std::collections::VecDeque;
use std::io::{ErrorKind, Write};

use org_agent_runtime::{Line, SessionEvent, MAX_OUTGOING_LINE_BYTES};

pub(super) enum Pending {
    Line(Line),
    Close,
    /// A `MidTurnDelivered` event: recorded only after the bytes before it are written.
    Delivered(SessionEvent),
    /// A carry-over part is fully written: (record digest, progress after it, whether last).
    CarryoverSent(String, crate::recovery::CarryoverProgress, bool),
}

/// Unwritten output in order. Once a write fails, later bytes are dropped (the stream is
/// broken mid-line) and queued deliveries surface for rollback.
#[derive(Default)]
pub(super) struct Outbox {
    items: VecDeque<Pending>,
    /// Bytes of the front line already written.
    offset: usize,
    /// Unwritten bytes across all queued lines.
    bytes: usize,
    failed: bool,
}

impl Outbox {
    pub(super) fn push(&mut self, item: Pending) {
        match item {
            Pending::Line(_) | Pending::CarryoverSent(..) if self.failed => {}
            Pending::Line(line) => {
                self.bytes += line.as_bytes().len();
                self.items.push_back(Pending::Line(line));
                if self.bytes > MAX_OUTGOING_LINE_BYTES {
                    // The runtime stopped reading: fail closed and end its input.
                    self.fail();
                    self.items.push_back(Pending::Close);
                }
            }
            item => self.items.push_back(item),
        }
    }

    pub(super) fn has_unwritten(&self) -> bool {
        self.bytes > 0
    }

    pub(super) fn failed(&self) -> bool {
        self.failed
    }

    /// Writes what the pipe accepts and returns the next marker that is now due, or `None`
    /// when the queue is empty or the pipe is full.
    pub(super) fn next_due(&mut self, stdin: &mut org_supervise::ChildStdin) -> Option<Pending> {
        loop {
            match self.items.front()? {
                Pending::Line(line) => {
                    let rest = &line.as_bytes()[self.offset..];
                    let len = rest.len();
                    match stdin.write(rest) {
                        Ok(n) if n == len => {
                            self.offset = 0;
                            self.bytes -= n;
                            self.items.pop_front();
                        }
                        Ok(n) if n > 0 => {
                            self.offset += n;
                            self.bytes -= n;
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(e) if e.kind() == ErrorKind::WouldBlock => return None,
                        _ => self.fail(),
                    }
                }
                Pending::Close => {
                    self.items.pop_front();
                    let _ = stdin.close();
                }
                _ => return self.items.pop_front(),
            }
        }
    }

    fn fail(&mut self) {
        self.failed = true;
        self.offset = 0;
        self.bytes = 0;
        self.items
            .retain(|item| matches!(item, Pending::Close | Pending::Delivered(_)));
    }
}
