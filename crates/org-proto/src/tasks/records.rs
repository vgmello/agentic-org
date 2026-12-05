//! Task wire records: details, views, checklist steps, comments, watchers, history,
//! dependencies, labels, and the patch field of updates.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ChecklistSection, TaskPriority, TaskStatus, WorkType};
use crate::attachments::AttachmentMeta;

/// Why a task was completed with required checklist steps unticked, and which steps
/// (`TASK-88`, `task_details.done_anyway_json`). The office sets it when `tasks.transition`
/// completes a task with a `done_anyway_reason`, and clears it when the task leaves `done`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDoneAnywayWire {
    pub reason: String,
    /// The IDs of the required steps that were unticked, in checklist order.
    pub steps: Vec<String>,
}

/// A task's attributed closing summary (`TASK-88`, `tasks.final_summary*`): who wrote it and
/// when. Only closing a task with one, or `tasks.final_summary`, sets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFinalSummaryWire {
    pub text: String,
    pub at: String,
    pub by_kind: String,
    pub by_id: String,
}

/// Optional structured bug/request payload (`doc-77` `task_details`). The definition of done
/// is the checklist's `dod` section (`TASK-88`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetailsWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what_happened: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(default)]
    pub severity_confirmed: bool,
    #[serde(default)]
    pub reopen_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affects_feature_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed_by_employee_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_triager_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_verifier_id: Option<String>,
    /// Set by the office only (`TASK-88`); ignored when a client sends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_anyway: Option<TaskDoneAnywayWire>,
}

/// Compact summary row for a dependency/dependent task reference (`TASK-77`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRefSummary {
    pub id: String,
    pub key: String,
    pub title: String,
    #[serde(rename = "type")]
    pub task_type: String,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_order: Option<u64>,
}

/// One unmet direct upstream `depends_on` prerequisite blocking a task (`TASK-84`).
/// Any direct prerequisite whose status is not `done` blocks downstream work until it reaches
/// `done` or the dependency edge is removed; `cancelled` flags cancelled prerequisites so
/// callers see immediately that the blocker will not complete on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockingDependencyWire {
    pub id: String,
    pub key: String,
    pub title: String,
    pub status: TaskStatus,
    #[serde(default)]
    pub cancelled: bool,
}

/// One checklist step attached to a task. `position` is 0-based within its `section`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistStepWire {
    pub id: String,
    #[serde(default)]
    pub section: ChecklistSection,
    pub position: u64,
    pub text: String,
    pub required: bool,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_by_employee_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    pub revision: u64,
}

/// One public shared comment on a task (`doc-79`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCommentWire {
    pub id: String,
    pub position: u64,
    pub author_id: String,
    pub created_at: String,
    #[serde(default)]
    pub body_markdown: String,
    /// Files attached to this comment (`TASK-98.4`, max 10).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentMeta>,
}

/// One watcher entry on a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWatcherWire {
    pub id: String,
    pub watcher_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher_id: Option<String>,
}

/// One immutable task history event (`doc-79`, `doc-84`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEventWire {
    pub task_id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<String>,
    pub actor_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    pub change: Value,
    pub payload_sha256: String,
}

/// Complete task summary returned by `tasks.list` and mutations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskView {
    pub id: String,
    pub office_code: String,
    pub number: u64,
    /// Human-readable office-coded reference (`T-A1`, `T-B37`, `ADR-0019`).
    pub key: String,
    pub revision: u64,
    /// Owning / accountable team (`doc-77`).
    pub team_id: String,
    /// Independent currently assigned team, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_team_id: Option<String>,
    /// Optional owning project (its `owner_team_id` matches `team_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(rename = "type")]
    pub task_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_type: Option<WorkType>,
    pub title: String,
    pub status: TaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub body_markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub milestone_id: Option<String>,
    pub priority: TaskPriority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// RFC 3339 start of the current continuous explicit `blocked` span (`TASK-84`).
    /// Preserved across in-place `blocked -> blocked` updates; cleared on unblock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_since: Option<String>,
    /// Opt-in flag marking an explicit `blocked` task as waiting on owner action (`TASK-84`).
    #[serde(default)]
    pub waiting_on_owner: bool,
    /// Derived dependency-block state (`TASK-84`): true when any direct `depends_on` prerequisite
    /// is not `done`. Auto-clears as soon as all prerequisites reach `done`.
    #[serde(default)]
    pub dependency_blocked: bool,
    /// Unmet direct upstream `depends_on` prerequisites (status != `done`), ordered by key (`TASK-84`).
    #[serde(default)]
    pub unmet_blocking_dependencies: Vec<BlockingDependencyWire>,
    /// First-class numeric rank/order index (`TASK-77`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_order: Option<u64>,
    /// First-class normalized searchable labels (`TASK-77`).
    #[serde(default)]
    pub labels: Vec<String>,
    /// First-class reference file paths (`TASK-77`).
    #[serde(default)]
    pub reference_files: Vec<String>,
    /// First-class modified file paths (`TASK-77`).
    #[serde(default)]
    pub modified_files: Vec<String>,
    /// Direct upstream task IDs this task depends on (`TASK-77`).
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Direct downstream task IDs that depend on this task (`TASK-77`).
    #[serde(default)]
    pub dependents: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<TaskDetailsWire>,
    /// The attributed closing summary (`TASK-88`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_summary: Option<TaskFinalSummaryWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub created_by_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    pub updated_by_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by_id: Option<String>,
    pub checklist_total: u64,
    pub checklist_done: u64,
    /// Acceptance criteria steps, and how many are ticked (`TASK-88`).
    #[serde(default)]
    pub ac_total: u64,
    #[serde(default)]
    pub ac_done: u64,
    /// Definition-of-done steps, and how many are ticked (`TASK-88`).
    #[serde(default)]
    pub dod_total: u64,
    #[serde(default)]
    pub dod_done: u64,
    /// Work steps, and how many are ticked (`TASK-88`).
    #[serde(default)]
    pub work_steps_total: u64,
    #[serde(default)]
    pub work_steps_done: u64,
    pub comment_count: u64,
    pub watcher_count: u64,
    /// `tasks.list` rows only: the assignee agent's live run on this task (`TASK-333.52`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<TaskRunSummary>,
    /// Total time spent on this task across completed and active agent runs, in milliseconds (`TASK-415`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_ms: Option<u64>,
}

/// Full inspected task with checklist, comments, attachments, watchers, history, and dependency summaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInspectResult {
    pub task: TaskView,
    #[serde(default)]
    pub checklist: Vec<ChecklistStepWire>,
    #[serde(default)]
    pub comments: Vec<TaskCommentWire>,
    /// Files attached directly to the task (`TASK-98.4`, max 20).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentMeta>,
    #[serde(default)]
    pub watchers: Vec<TaskWatcherWire>,
    #[serde(default)]
    pub depends_on_tasks: Vec<TaskRefSummary>,
    #[serde(default)]
    pub dependent_tasks: Vec<TaskRefSummary>,
    #[serde(default)]
    pub history: Vec<TaskEventWire>,
    /// The assignee agent's run for this task: its live turn, or a queued wake (`TASK-333.44`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<TaskRunView>,
}

/// The assignee agent's run for a task: `running` while its live turn serves the task, `queued`
/// while a wake for it waits, and `blocked` (with the blocker) when either waits on something
/// (`TASK-333.44`, `TASK-333.52`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRunView {
    pub member_id: String,
    pub state: TaskRunState,
    /// What the live turn serving the task is doing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_phase: Option<crate::sessions::ActivityPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<crate::sessions::Blocker>,
}

/// A `tasks.list` row's run: the state, and the blocker's kind only (`TASK-333.52`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRunSummary {
    pub state: TaskRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskRunState {
    Queued,
    Running,
    Blocked,
}

/// Directed edge in a task dependency hierarchy (`TASK-77`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDependencyEdge {
    /// Task that depends on `depends_on_task_id`.
    pub task_id: String,
    /// Upstream prerequisite task ID.
    pub depends_on_task_id: String,
}

/// Full upstream + downstream dependency hierarchy for one task (`TASK-77`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDependenciesResult {
    pub task: TaskRefSummary,
    /// Direct upstream tasks (`this` depends on them).
    pub direct_depends_on: Vec<TaskRefSummary>,
    /// Direct downstream tasks (they depend on `this`).
    pub direct_dependents: Vec<TaskRefSummary>,
    /// Transitive upstream ancestors in topological BFS depth order.
    pub transitive_depends_on: Vec<TaskRefSummary>,
    /// Transitive downstream descendants in topological BFS depth order.
    pub transitive_dependents: Vec<TaskRefSummary>,
    /// All edges in the induced dependency subgraph around `task`.
    pub edges: Vec<TaskDependencyEdge>,
}

/// Label summary with matching task count (`TASK-77`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskLabelSummary {
    pub label: String,
    pub task_count: u64,
}

/// Explicit double-optional patch field for `tasks.update` (absent = keep, `Some(None)` = clear,
/// `Some(Some(v))` = set).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum PatchField<T> {
    #[default]
    Unchanged,
    Set(Option<T>),
}

impl<T: Serialize> Serialize for PatchField<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unchanged => serializer.serialize_none(),
            Self::Set(val) => val.serialize(serializer),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::Set(Option::<T>::deserialize(deserializer)?))
    }
}

impl<T> PatchField<T> {
    pub fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }
}
