//! Which task an agent's run serves, for task reads (`TASK-333.44`, `TASK-333.52`).

use std::collections::HashMap;

use org_proto::sessions::{Blocker, SessionState};
use org_proto::tasks::{TaskRunState, TaskRunSummary, TaskRunView, TaskView};

use crate::pump::SessionRuntimeState;
use crate::wake::WakeKind;

use super::{set_waiting_messages_count, SessionManager};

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

    /// Drops the agent's queued task-assignment wake for `task_key`: the task closed, so the
    /// wake must not start a turn or show as a queued run.
    pub fn drop_task_wake(&self, employee_id: &str, task_key: &str) {
        let _lock = self.employee_locks.lock(employee_id);
        let Some(mut queue) = self.store.read_pending_wakes(employee_id).ok().flatten() else {
            return;
        };
        let before = queue.items.len();
        queue
            .items
            .retain(|i| !(i.kind == WakeKind::TaskAssignment && i.source_id == task_key));
        if queue.items.len() == before {
            return;
        }
        let tokens = self.bindings.active_tokens();
        let refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
        if self
            .store
            .write_pending_wakes_redacted(&queue, &refs)
            .is_ok()
        {
            set_waiting_messages_count(&self.waiting_messages, employee_id, queue.items.len());
        }
    }

    /// Binds the agent's running turn to `task_key`, when the agent starts or comments on a task
    /// assigned to it mid-turn. The binding ends with the turn.
    pub fn bind_turn_task(&self, employee_id: &str, task_key: &str) {
        self.with_live_state(employee_id, |st| {
            if matches!(
                st.state,
                SessionState::Running | SessionState::WaitingApproval
            ) {
                st.serving_task = Some(task_key.to_owned());
            }
        });
    }

    /// Sets each `tasks.list` row's compact run from live sessions only: no store read per row.
    /// The blocker kind needs the session-read check, run at most once per serving agent.
    pub fn annotate_task_runs(&self, caller_id: &str, tasks: &mut [TaskView]) {
        let serving: HashMap<String, (String, Option<Blocker>)> = {
            let reg = self.registry.lock().unwrap_or_else(|p| p.into_inner());
            reg.live
                .iter()
                .filter_map(|(id, handle)| {
                    let st = handle.state.lock().unwrap_or_else(|p| p.into_inner());
                    let task = st.serving_task.clone()?;
                    Some((id.clone(), (task, st.to_view().blocker())))
                })
                .collect()
        };
        if serving.is_empty() {
            return;
        }
        for task in tasks {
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

fn run_state(serving: bool, blocked: bool) -> TaskRunState {
    match (blocked, serving) {
        (true, _) => TaskRunState::Blocked,
        (false, true) => TaskRunState::Running,
        (false, false) => TaskRunState::Queued,
    }
}
