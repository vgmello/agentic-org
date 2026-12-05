//! Which task an agent's run serves and how much working time tasks accrue, for task reads
//! (`TASK-333.44`, `TASK-333.52`, `TASK-415`).

use std::collections::HashMap;
use std::time::Instant;

use org_office::organization_family::records::EmployeeStatus;
use org_proto::sessions::{Blocker, SessionState};
use org_proto::tasks::{TaskRunState, TaskRunSummary, TaskRunView, TaskView};

use crate::partition::PartitionKey;
use crate::pump::SessionRuntimeState;
use crate::wake::WakeKind;

use super::SessionManager;

type LiveTaskSnapshot = (
    HashMap<String, (String, Option<Blocker>)>,
    HashMap<String, u64>,
);

impl SessionManager {
    /// The agent's run on `task_key`: `running` (with its activity) while its live turn serves
    /// the task, else `queued` while a task-assignment wake for it waits; `blocked` with the
    /// session's blocker when either waits on something. The blocker's IDs, tool and reason ride
    /// along only for a caller allowed to read that session.
    pub fn task_run(
        &self,
        caller_id: &str,
        employee_id: &str,
        task_key: &str,
    ) -> Option<TaskRunView> {
        let serving = self
            .with_live_state(employee_id, |st| {
                st.serving_task.as_deref() == Some(task_key)
            })
            .unwrap_or(false);
        if !serving {
            let queue = self.store.read_pending_wakes(employee_id).ok().flatten()?;
            queue
                .items
                .iter()
                .any(|i| i.kind == WakeKind::TaskAssignment && i.source_id == task_key)
                .then_some(())?;
        }
        let view = self.current_view(employee_id).ok()?.0;
        let blocker = view.blocker();
        let may_read = self
            .authorize_session_read(caller_id, false, employee_id)
            .is_ok();
        Some(TaskRunView {
            member_id: employee_id.to_owned(),
            state: run_state(serving, blocker.is_some()),
            activity_phase: view.activity_phase.filter(|_| serving),
            blocker: blocker.filter(|_| may_read),
        })
    }

    /// Binds the agent's running turn to `task_key`, when the agent starts or comments on a task
    /// assigned to it mid-turn. Re-binding the same task preserves its elapsed timer; switching
    /// tasks flushes the previous task's elapsed time outside the state lock (`TASK-415`).
    pub fn bind_turn_task(&self, employee_id: &str, task_key: &str) {
        let finished = {
            let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
            let Some(handle) = reg.live.get(employee_id) else {
                return;
            };
            if is_private_partition(handle.partition.as_ref()) {
                return;
            }
            let mut st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
            if !matches!(
                st.state,
                SessionState::Running | SessionState::WaitingApproval
            ) {
                return;
            }
            let now = Instant::now();
            if st.serving_task.as_deref() == Some(task_key) {
                st.arm_serving_task(now);
                None
            } else {
                let prev = st.take_serving_task_elapsed(now);
                st.serving_task = Some(task_key.to_owned());
                st.serving_task_started_at = Some(now);
                prev
            }
        };
        if let Some((prev_task, elapsed_ms)) = finished {
            let _ = self.store.record_task_working_ms(&prev_task, elapsed_ms);
        }
    }

    /// Total time spent on `task_key` across completed and active runs, in milliseconds
    /// (`TASK-415`). Visible to any authorized task reader (active member or owner) without
    /// exposing private session details; fails closed (`None`) for unauthorized callers.
    pub fn task_working_ms(&self, caller_id: &str, task_key: &str) -> Option<u64> {
        if !self.is_authorized_task_reader(caller_id) {
            return None;
        }
        let completed = self.store.completed_task_working_ms(task_key);
        let active = self.active_task_elapsed_ms(task_key, Instant::now());
        Some(completed.saturating_add(active))
    }

    /// Sets each `tasks.list` row's compact run and aggregated `working_ms` from live sessions
    /// and the in-memory completed-run cache (zero disk I/O per row). The blocker kind still
    /// requires session-read authorization; `working_ms` is visible to any authorized task reader.
    pub fn annotate_task_runs(&self, caller_id: &str, tasks: &mut [TaskView]) {
        if tasks.is_empty() {
            return;
        }
        let may_read_working_time = self.is_authorized_task_reader(caller_id);
        let (serving, active_elapsed) = self.snapshot_live_tasks(Instant::now());
        let completed = if may_read_working_time {
            self.store.snapshot_task_working_ms()
        } else {
            HashMap::new()
        };
        for task in tasks {
            if may_read_working_time {
                let base = completed.get(&task.key).copied().unwrap_or(0);
                let live = active_elapsed.get(&task.key).copied().unwrap_or(0);
                task.working_ms = Some(base.saturating_add(live));
            }
            let Some(assignee) = task.assignee_id.as_deref() else {
                continue;
            };
            let Some((_, blocker)) = serving.get(assignee).filter(|(key, _)| *key == task.key)
            else {
                continue;
            };
            let blocker_kind = blocker
                .as_ref()
                .filter(|_| {
                    self.authorize_session_read(caller_id, false, assignee)
                        .is_ok()
                })
                .map(|b| b.kind().to_owned());
            task.run = Some(TaskRunSummary {
                state: run_state(true, blocker.is_some()),
                blocker_kind,
            });
        }
    }

    fn is_authorized_task_reader(&self, caller_id: &str) -> bool {
        if self.is_owner_actor(caller_id) {
            return true;
        }
        self.office
            .load_employee(caller_id)
            .ok()
            .flatten()
            .is_some_and(|e| e.status == EmployeeStatus::Active)
    }

    fn snapshot_live_tasks(&self, now: Instant) -> LiveTaskSnapshot {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        let mut serving = HashMap::new();
        let mut active_elapsed: HashMap<String, u64> = HashMap::new();
        for (id, handle) in &reg.live {
            let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(task) = st.serving_task.clone() {
                serving.insert(id.clone(), (task, st.to_view().blocker()));
            }
            if !is_private_partition(handle.partition.as_ref()) {
                if let Some((task, elapsed_ms)) = st.active_serving_task_elapsed(now) {
                    active_elapsed
                        .entry(task.to_owned())
                        .and_modify(|v| *v = v.saturating_add(elapsed_ms))
                        .or_insert(elapsed_ms);
                }
            }
        }
        (serving, active_elapsed)
    }

    fn active_task_elapsed_ms(&self, task_key: &str, now: Instant) -> u64 {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        let mut total = 0u64;
        for handle in reg.live.values() {
            if is_private_partition(handle.partition.as_ref()) {
                continue;
            }
            let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((key, elapsed_ms)) = st.active_serving_task_elapsed(now) {
                if key == task_key {
                    total = total.saturating_add(elapsed_ms);
                }
            }
        }
        total
    }

    fn with_live_state<T>(
        &self,
        employee_id: &str,
        f: impl FnOnce(&mut SessionRuntimeState) -> T,
    ) -> Option<T> {
        let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        let handle = reg.live.get(employee_id)?;
        let mut st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
        Some(f(&mut st))
    }
}

pub(super) fn is_private_partition(partition: Option<&PartitionKey>) -> bool {
    partition.is_some_and(|key| key.caller_id().is_some() || key.dm_sender_id().is_some())
}

fn run_state(serving: bool, blocked: bool) -> TaskRunState {
    match (blocked, serving) {
        (true, _) => TaskRunState::Blocked,
        (false, true) => TaskRunState::Running,
        (false, false) => TaskRunState::Queued,
    }
}
