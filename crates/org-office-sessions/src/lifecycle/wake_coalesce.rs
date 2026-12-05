//! Short in-memory burst-coalescing window for rapid idle-agent wake notifications (`TASK-458`).
//!
//! When an idle agent receives several task, review, or DM wakes within `wake_coalesce_window`,
//! all items persist durably in `pending-wakes.v1.json` immediately and a single bounded flush
//! worker dispatches them together into one coalesced wake turn once the window elapses.

use std::time::{Duration, Instant};

use org_office::organization_family::records::{Employee, EmployeeStatus};

use crate::manager::{is_admissions_closed, spawn_bg_worker_checked, SessionManager};
use crate::wake::{WakeHoldReason, WakeKind, WakeOutcome};

const SLEEP_SLICE: Duration = Duration::from_millis(50);

impl SessionManager {
    /// Schedules or joins an active burst-coalescing window for an idle active agent.
    /// Returns `Some(WakeOutcome::Queued { reason: WakeHoldReason::Coalescing })` when dispatch
    /// should wait for the flush timer, or `None` when the caller should dispatch normally.
    pub(super) fn try_coalesce_burst(
        &self,
        employee: &Employee,
        kind: WakeKind,
    ) -> Option<WakeOutcome> {
        let window = self.config.wake_coalesce_window;
        if window.is_zero() || !kind.is_burst_coalescable() || is_admissions_closed(self) {
            return None;
        }
        let emp_id = employee.id.as_str();
        if employee.status != EmployeeStatus::Active
            || self.has_active_managed_turn(emp_id)
            || self.has_active_external_lease(emp_id)
            || self
                .dispatching_wakes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(emp_id)
            || self
                .store
                .read_suspended_state(emp_id)
                .ok()
                .flatten()
                .is_some()
        {
            return None;
        }
        let mgr = self.weak_self().and_then(|w| w.upgrade())?;
        let now = Instant::now();
        let deadline = now + window;
        let should_spawn = {
            let mut map = self
                .pending_coalesce
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(&existing) = map.get(emp_id) {
                if now < existing {
                    false
                } else {
                    map.insert(emp_id.to_owned(), deadline);
                    true
                }
            } else {
                map.insert(emp_id.to_owned(), deadline);
                true
            }
        };
        if should_spawn {
            let emp = emp_id.to_owned();
            if !spawn_bg_worker_checked(&mgr, "org-wake-coalesce", move |m| {
                m.run_coalesce_flush(emp, deadline);
            }) {
                self.clear_coalesce_if_matches(emp_id, deadline);
                return None;
            }
        }
        Some(WakeOutcome::Queued {
            reason: WakeHoldReason::Coalescing,
        })
    }

    /// Returns `true` if `employee_id` currently has an unexpired burst-coalescing deadline,
    /// pruning expired deadlines in place.
    pub(super) fn is_coalesce_window_active(&self, employee_id: &str) -> bool {
        let now = Instant::now();
        let mut map = self
            .pending_coalesce
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match map.get(employee_id).copied() {
            Some(deadline) if now < deadline => true,
            Some(_) => {
                map.remove(employee_id);
                false
            }
            None => false,
        }
    }

    pub(crate) fn clear_pending_coalesce(&self, employee_id: &str) {
        self.pending_coalesce
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(employee_id);
    }

    fn run_coalesce_flush(&self, employee_id: String, deadline: Instant) {
        loop {
            if is_admissions_closed(self) {
                self.clear_coalesce_if_matches(&employee_id, deadline);
                return;
            }
            let still_mine = self
                .pending_coalesce
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&employee_id)
                .copied()
                == Some(deadline);
            if !still_mine {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(SLEEP_SLICE));
        }
        self.clear_coalesce_if_matches(&employee_id, deadline);
        if !is_admissions_closed(self) {
            let _ = self.process_due_wakes_for(&employee_id);
        }
    }

    fn clear_coalesce_if_matches(&self, employee_id: &str, deadline: Instant) {
        let mut map = self
            .pending_coalesce
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if map.get(employee_id).copied() == Some(deadline) {
            map.remove(employee_id);
        }
    }
}
