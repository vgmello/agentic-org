//! Per-member capped exponential backoff for the background wake-retry loop (`TASK-333.3`).
//!
//! A wake held on [`WakeHoldReason::AdmissionRefused`] or [`WakeHoldReason::BudgetHold`] is
//! retried from 2 s doubling to 5 min instead of every loop tick. A new wake for the member (its
//! queue's newest seen item changes) or a change to its stored hold (another path, such as lifting
//! the office budget hold, already retried it) makes it due on the next tick. One log line
//! marks a hold beginning or changing reason and one marks it clearing; retries log nothing.

use std::collections::HashMap;

use crate::credentials::now_ms;
use crate::manager::SessionManager;
use crate::wake::{WakeHoldReason, WakeOutcome};

use super::usage::flush_pending_usage;

const FIRST_DELAY_MS: u64 = 2_000;
const MAX_DELAY_MS: u64 = 5 * 60 * 1_000;

#[derive(Debug, Clone)]
struct MemberBackoff {
    reason: WakeHoldReason,
    delay_ms: u64,
    next_due_ms: u64,
    /// Newest queued wake ID at the last attempt; a change means a new wake arrived.
    newest_item: Option<String>,
}

/// Loop-owned backoff state, keyed by employee ID.
#[derive(Debug, Default)]
pub(crate) struct WakeBackoff {
    members: HashMap<String, MemberBackoff>,
    next_full_scan: u64,
}

fn backs_off(reason: WakeHoldReason) -> bool {
    matches!(
        reason,
        WakeHoldReason::AdmissionRefused | WakeHoldReason::BudgetHold
    )
}

impl WakeBackoff {
    /// Current delay for `employee_id`, if it is backing off.
    #[cfg(test)]
    pub(crate) fn delay_ms(&self, employee_id: &str) -> Option<u64> {
        self.members.get(employee_id).map(|m| m.delay_ms)
    }

    /// Due when the backoff elapsed, a new wake arrived, or the stored hold changed or cleared
    /// (another path, such as lifting the budget hold, already retried the member).
    fn due(&self, employee_id: &str, now: u64, queue: &QueueMark) -> bool {
        self.members.get(employee_id).is_none_or(|m| {
            now >= m.next_due_ms
                || m.newest_item != queue.newest_item
                || queue.hold != Some(m.reason)
        })
    }

    fn record(
        &mut self,
        employee_id: &str,
        outcome: &WakeOutcome,
        now: u64,
        newest_item: Option<String>,
    ) {
        let held = match outcome {
            WakeOutcome::Queued { reason } if backs_off(*reason) => Some(*reason),
            _ => None,
        };
        match (held, self.members.get_mut(employee_id)) {
            (Some(reason), Some(m)) if m.reason == reason => {
                m.delay_ms = m.delay_ms.saturating_mul(2).min(MAX_DELAY_MS);
                m.next_due_ms = now.saturating_add(m.delay_ms);
                m.newest_item = newest_item;
            }
            (Some(reason), _) => {
                eprintln!(
                    "org-office-sessions: wakes for {employee_id} held ({}); retrying with backoff up to {}s",
                    reason.as_str(),
                    MAX_DELAY_MS / 1_000
                );
                self.members.insert(
                    employee_id.to_owned(),
                    MemberBackoff {
                        reason,
                        delay_ms: FIRST_DELAY_MS,
                        next_due_ms: now.saturating_add(FIRST_DELAY_MS),
                        newest_item,
                    },
                );
            }
            (None, Some(_)) => {
                self.members.remove(employee_id);
                eprintln!(
                    "org-office-sessions: wakes for {employee_id} no longer held for admission or budget"
                );
            }
            (None, None) => {}
        }
    }
}

/// What the retry loop compares against a member's backoff state.
#[derive(Debug, Default)]
struct QueueMark {
    has_work: bool,
    newest_item: Option<String>,
    hold: Option<WakeHoldReason>,
}

impl SessionManager {
    /// A suspended member's hold lives on its suspended record, not on its (possibly empty)
    /// pending queue, so the hold is read from there when one exists.
    fn queue_mark(&self, employee_id: &str) -> QueueMark {
        let queue = self.store.read_pending_wakes(employee_id).ok().flatten();
        let newest_item = queue.as_ref().and_then(|q| q.seen_item_ids.last().cloned());
        let has_items = queue.as_ref().is_some_and(|q| !q.items.is_empty());
        let queue_hold = queue
            .filter(|q| !q.items.is_empty())
            .and_then(|q| q.hold_reason);
        let (has_work, hold) = match self.store.read_suspended_state(employee_id) {
            Ok(Some(susp)) => (true, susp.hold_reason.or(queue_hold)),
            Ok(None) => (has_items, queue_hold),
            Err(_) => (true, queue_hold),
        };
        QueueMark {
            newest_item,
            hold,
            has_work,
        }
    }

    /// [`Self::process_due_wakes`] for the retry loop: flushes usage for every member, but skips
    /// members still inside their hold backoff. Returns the members whose wakes were attempted.
    pub(crate) fn process_due_wakes_with_backoff(
        &self,
        backoff: &mut WakeBackoff,
        now: u64,
    ) -> Vec<String> {
        let Ok(ids) = self.store.list_employee_ids() else {
            return Vec::new();
        };
        backoff.members.retain(|id, _| ids.contains(id));
        // Retain periodic reconciliation (including inactive employee cleanup), but avoid
        // opening organization projections for every idle member every two seconds.
        let full_scan = now >= backoff.next_full_scan;
        if full_scan {
            backoff.next_full_scan = now.saturating_add(60_000);
        }
        let mut attempted = Vec::new();
        for emp_id in ids {
            let _ = flush_pending_usage(&self.office, &self.store, &emp_id);
            let mark = self.queue_mark(&emp_id);
            if (!full_scan && !mark.has_work && !backoff.members.contains_key(&emp_id))
                || !backoff.due(&emp_id, now, &mark)
            {
                continue;
            }
            let outcome = self.process_due_wakes_for(&emp_id);
            let newest = match outcome {
                WakeOutcome::Queued { reason } if backs_off(reason) => {
                    self.queue_mark(&emp_id).newest_item
                }
                _ => None,
            };
            backoff.record(&emp_id, &outcome, now, newest);
            attempted.push(emp_id);
        }
        attempted
    }

    /// Wall-clock entry point used by the background loop.
    pub(super) fn process_due_wakes_backoff_now(&self, backoff: &mut WakeBackoff) {
        let _ = self.process_due_wakes_with_backoff(backoff, now_ms());
    }
}
