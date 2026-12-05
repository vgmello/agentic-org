//! Pool-failover request built by the pump when a run must be relaunched.

use super::PumpContext;

/// Request to relaunch a failed turn on the next eligible connection in the frozen pool (`doc-88` §7).
#[derive(Clone, Debug)]
pub(crate) struct FailoverRequest {
    pub employee_id: String,
    pub failed_run_id: String,
    pub failed_runtime_id: String,
    pub failed_runtime_session_id: Option<String>,
    pub failed_connection_id: String,
    pub failed_auth_mode: Option<org_office::organization_family::records::ProviderAuthMode>,
    pub objective: String,
    /// Lightweight bound attachment IDs preserved across heterogeneous runtime failover (`TASK-98.3`).
    pub attachment_ids: Vec<String>,
    pub workspace: Option<String>,
    pub task_ref: Option<String>,
    pub tried_connections: Vec<String>,
    pub oauth_refresh_attempted: bool,
    pub oauth_token_fp: Option<String>,
    pub reason: &'static str,
    pub rate_limit_resets_at: Option<String>,
    /// The failed run's [`PumpContext::stop_epoch`]: a later explicit stop abandons the failover.
    pub stop_epoch: u64,
    /// The Chief of Staff partition the failed run served (`TASK-80.1`): its relaunch serves the
    /// same one and so acts for exactly the same caller ([`Self::acting_for_caller_id`]).
    pub partition: Option<crate::partition::PartitionKey>,
    pub turn_override: crate::router::TurnModelOverride,
}

impl FailoverRequest {
    /// The member the failed run (and so its relaunch) acts for; `None` for nobody.
    pub(crate) fn acting_for_caller_id(&self) -> Option<&str> {
        self.partition
            .as_ref()
            .and_then(crate::partition::PartitionKey::caller_id)
    }
}
/// A relaunch of the same input on the same route (`warm_route_stale`, `resume_failed`).
pub(crate) fn build_stale_failover_request(
    ctx: &PumpContext,
    failed_runtime_session_id: Option<String>,
    objective: String,
    attachment_ids: Vec<String>,
    reason: &'static str,
) -> FailoverRequest {
    FailoverRequest {
        employee_id: ctx.employee_id.clone(),
        failed_run_id: ctx.run_id.clone(),
        failed_runtime_id: ctx.runtime.id().as_str().to_owned(),
        failed_runtime_session_id,
        failed_connection_id: ctx.connection_id.clone().unwrap_or_default(),
        failed_auth_mode: ctx.auth_mode,
        objective,
        attachment_ids,
        workspace: ctx.workspace.clone(),
        task_ref: ctx.task_ref.clone(),
        tried_connections: Vec::new(),
        oauth_refresh_attempted: false,
        oauth_token_fp: ctx.oauth_token_fp.clone(),
        reason,
        rate_limit_resets_at: None,
        stop_epoch: ctx.stop_epoch,
        partition: ctx.partition_key(),
        turn_override: ctx.turn_override.clone(),
    }
}
