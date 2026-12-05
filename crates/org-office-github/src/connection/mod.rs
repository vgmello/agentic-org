//! Office-side GitHub agent-account connection service (`ADR-0051`).
//!
//! No background poller thread is spawned: `github.connection.status` performs at most one
//! single-flight GitHub poll per `interval_secs` (respecting `slow_down`). The mutex is never held
//! across network I/O; before writing the vault on token acquisition, the service re-acquires the
//! mutex and verifies that the active `flow_id` still matches so `disconnect` during an in-flight
//! poll can never reconnect.

pub(crate) mod vault;

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use org_github::device::{
    fetch_authenticated_user, poll_device_token, start_device_flow, DevicePollOutcome,
    MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS, PUBLIC_APP_CLIENT_ID,
};
use org_github::{GitHubError, GitHubHttpClient, SystemGitHubHttpClient};
use org_office::Office;
use org_proto::github::{
    AccountView, GitHubConnectionDisconnect, GitHubConnectionDisconnectResult,
    GitHubConnectionError, GitHubConnectionStart, GitHubConnectionStartResult,
    GitHubConnectionState, GitHubConnectionStatus, PendingDeviceFlow,
    GITHUB_APPLICATIONS_SETTINGS_URL,
};
use org_proto::{ApiError, ErrorCode, Request, Response};
use zeroize::Zeroizing;

/// Monotonic + wall-clock source for deterministic device-flow polling and expiry tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn now_epoch_ms(&self) -> u64;
}

/// Production wall + monotonic clock.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn now_epoch_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

struct PendingFlow {
    flow_id: u64,
    initiator_member_id: String,
    device_code: Zeroizing<String>,
    user_code: String,
    verification_uri: String,
    expires_at_instant: Instant,
    expires_at: String,
    interval_secs: u64,
    next_poll_at: Instant,
    poll_in_flight: bool,
}

#[derive(Default)]
struct ConnectionState {
    epoch: u64,
    next_flow_id: u64,
    pending: Option<PendingFlow>,
    last_error: Option<GitHubConnectionError>,
}

/// RAII guard that releases `poll_in_flight` even if the outbound poll panics.
struct PollFlightGuard<'a> {
    state: &'a Mutex<ConnectionState>,
    flow_id: u64,
    armed: bool,
}

impl<'a> PollFlightGuard<'a> {
    fn new(state: &'a Mutex<ConnectionState>, flow_id: u64) -> Self {
        Self {
            state,
            flow_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PollFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pending) = guard.pending.as_mut() {
            if pending.flow_id == self.flow_id {
                pending.poll_in_flight = false;
            }
        }
    }
}

/// Office-side GitHub connection service for the organization's agent account.
pub struct GitHubService {
    office: Arc<Office>,
    http: Arc<dyn GitHubHttpClient>,
    clock: Arc<dyn Clock>,
    client_id: String,
    state: Mutex<ConnectionState>,
    change_counter: AtomicU64,
    on_change: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl fmt::Debug for GitHubService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubService")
            .field("office_id", &self.office.info().office_id)
            .field(
                "change_counter",
                &self.change_counter.load(Ordering::Acquire),
            )
            .finish()
    }
}

impl GitHubService {
    /// Creates a production service backed by [`SystemGitHubHttpClient`] and [`SystemClock`].
    pub fn new(office: Arc<Office>) -> Self {
        Self::with_http_client(office, Arc::new(SystemGitHubHttpClient))
    }

    /// Creates a service with an explicitly injected [`GitHubHttpClient`].
    pub fn with_http_client(office: Arc<Office>, http: Arc<dyn GitHubHttpClient>) -> Self {
        Self {
            office,
            http,
            clock: Arc::new(SystemClock),
            client_id: PUBLIC_APP_CLIENT_ID.to_owned(),
            state: Mutex::new(ConnectionState::default()),
            change_counter: AtomicU64::new(1),
            on_change: None,
        }
    }

    /// Overrides the clock source (for deterministic tests).
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Registers a notification callback invoked after a credential connect or disconnect.
    pub fn with_on_change(mut self, on_change: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_change = Some(on_change);
        self
    }

    /// Monotonic in-memory change counter (starts at 1 on boot; bumped on connect/disconnect).
    pub fn change_counter(&self) -> u64 {
        self.change_counter.load(Ordering::Acquire)
    }

    /// Loads and unwraps the stored GitHub agent token, if connected.
    pub fn agent_token(&self) -> Result<Option<Zeroizing<String>>, ApiError> {
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        vault::load_agent_token(&self.office)
    }

    /// Dispatches `github.connection.{start,status,disconnect}` RPCs.
    pub fn dispatch(&self, caller_member_id: Option<&str>, request: &Request) -> Option<Response> {
        if request.is::<GitHubConnectionStart>() {
            return Some(self.handle_start_rpc(caller_member_id, request));
        }
        if request.is::<GitHubConnectionStatus>() {
            return Some(self.handle_status_rpc(caller_member_id, request));
        }
        if request.is::<GitHubConnectionDisconnect>() {
            return Some(self.handle_disconnect_rpc(caller_member_id, request));
        }
        None
    }

    fn handle_start_rpc(&self, caller_member_id: Option<&str>, request: &Request) -> Response {
        let Some(caller_id) = caller_member_id else {
            return Response::error(
                request.id,
                ApiError::new(ErrorCode::NotBound, "connection is not bound"),
            );
        };
        if request.params::<GitHubConnectionStart>().is_err() {
            return Response::error(
                request.id,
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    "invalid github.connection.start parameters",
                ),
            );
        }
        match self.start(caller_id) {
            Ok(result) => Response::ok::<GitHubConnectionStart>(request.id, &result)
                .unwrap_or_else(|_| internal_error(request.id)),
            Err(err) => Response::error(request.id, err),
        }
    }

    fn handle_status_rpc(&self, caller_member_id: Option<&str>, request: &Request) -> Response {
        let Some(caller_id) = caller_member_id else {
            return Response::error(
                request.id,
                ApiError::new(ErrorCode::NotBound, "connection is not bound"),
            );
        };
        if request.params::<GitHubConnectionStatus>().is_err() {
            return Response::error(
                request.id,
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    "invalid github.connection.status parameters",
                ),
            );
        }
        match self.status(caller_id) {
            Ok(view) => Response::ok::<GitHubConnectionStatus>(request.id, &view)
                .unwrap_or_else(|_| internal_error(request.id)),
            Err(err) => Response::error(request.id, err),
        }
    }

    fn handle_disconnect_rpc(&self, caller_member_id: Option<&str>, request: &Request) -> Response {
        let Some(caller_id) = caller_member_id else {
            return Response::error(
                request.id,
                ApiError::new(ErrorCode::NotBound, "connection is not bound"),
            );
        };
        if request.params::<GitHubConnectionDisconnect>().is_err() {
            return Response::error(
                request.id,
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    "invalid github.connection.disconnect parameters",
                ),
            );
        }
        match self.disconnect(caller_id) {
            Ok(result) => Response::ok::<GitHubConnectionDisconnect>(request.id, &result)
                .unwrap_or_else(|_| internal_error(request.id)),
            Err(err) => Response::error(request.id, err),
        }
    }

    /// Starts a new GitHub device flow for the organization's agent account (owner, HQ only).
    pub fn start(&self, caller_id: &str) -> Result<GitHubConnectionStartResult, ApiError> {
        self.require_owner(caller_id)?;
        self.require_hq_for_start()?;
        if self.office.secrets_key().is_none() {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "office secrets key unavailable; cannot store GitHub agent credentials",
            ));
        }
        let start_epoch = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.epoch
        };

        let started = start_device_flow(self.http.as_ref(), &self.client_id)
            .map_err(|e| map_github_error(&e))?;

        let now = self.clock.now();
        let now_ms = self.clock.now_epoch_ms();
        let expires_at_instant = now + Duration::from_secs(started.expires_in);
        let expires_at_ms = now_ms.saturating_add(started.expires_in.saturating_mul(1000));
        let expires_at = format_rfc3339_ms_or_fallback(expires_at_ms);
        let interval_secs = started
            .interval
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);

        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.epoch != start_epoch {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "GitHub connection was disconnected while starting device flow; retry",
            ));
        }
        guard.next_flow_id = guard.next_flow_id.saturating_add(1);
        let flow_id = guard.next_flow_id;
        guard.last_error = None;
        guard.pending = Some(PendingFlow {
            flow_id,
            initiator_member_id: caller_id.to_owned(),
            device_code: started.device_code,
            user_code: started.user_code.clone(),
            verification_uri: started.verification_uri.clone(),
            expires_at_instant,
            expires_at: expires_at.clone(),
            interval_secs,
            next_poll_at: now + Duration::from_secs(interval_secs),
            poll_in_flight: false,
        });
        Ok(GitHubConnectionStartResult {
            user_code: started.user_code,
            verification_uri: started.verification_uri,
            expires_at,
            interval_secs,
        })
    }

    /// Inspects connection status (any active person), performing at most one single-flight poll
    /// against GitHub when a flow is pending and its poll interval has elapsed.
    pub fn status(&self, caller_id: &str) -> Result<AccountView, ApiError> {
        self.require_active_person(caller_id)?;
        let poll_claim = self.try_claim_poll();
        let mut changed = false;
        if let Some((flow_id, device_code, interval_secs)) = poll_claim {
            changed = self.execute_single_flight_poll(flow_id, &device_code, interval_secs)?;
        }
        let view = self.snapshot_view(caller_id)?;
        if changed {
            if let Some(cb) = &self.on_change {
                cb();
            }
        }
        Ok(view)
    }

    /// Cancels any pending device flow and deletes the stored agent credential (owner only).
    pub fn disconnect(
        &self,
        caller_id: &str,
    ) -> Result<GitHubConnectionDisconnectResult, ApiError> {
        self.require_owner(caller_id)?;
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.epoch = guard.epoch.saturating_add(1);
            guard.pending = None;
            guard.last_error = None;
            vault::delete_agent_token(&self.office)?;
            self.change_counter.fetch_add(1, Ordering::AcqRel);
        }
        if let Some(cb) = &self.on_change {
            cb();
        }
        Ok(GitHubConnectionDisconnectResult {
            account: AccountView {
                state: GitHubConnectionState::Disconnected,
                login: None,
                connected_at: None,
                pending: None,
                last_error: None,
            },
            revoke_note: format!(
                "Disconnected locally. To revoke access at GitHub, remove the Agentic Org app grant at {GITHUB_APPLICATIONS_SETTINGS_URL} while signed in as the machine account."
            ),
        })
    }

    fn try_claim_poll(&self) -> Option<(u64, Zeroizing<String>, u64)> {
        let now = self.clock.now();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let pending = guard.pending.as_mut()?;
        if now >= pending.expires_at_instant {
            guard.pending = None;
            guard.last_error = Some(GitHubConnectionError::Expired);
            return None;
        }
        if pending.poll_in_flight || now < pending.next_poll_at {
            return None;
        }
        pending.poll_in_flight = true;
        Some((
            pending.flow_id,
            pending.device_code.clone(),
            pending.interval_secs,
        ))
    }

    fn execute_single_flight_poll(
        &self,
        flow_id: u64,
        device_code: &Zeroizing<String>,
        interval_secs: u64,
    ) -> Result<bool, ApiError> {
        let mut flight_guard = PollFlightGuard::new(&self.state, flow_id);
        let outcome = poll_device_token(
            self.http.as_ref(),
            &self.client_id,
            device_code.as_str(),
            interval_secs,
        );
        match outcome {
            Ok(DevicePollOutcome::Token(token)) => {
                let user_res = fetch_authenticated_user(self.http.as_ref(), token.as_str());
                let connected_at = format_rfc3339_ms_or_fallback(self.clock.now_epoch_ms());
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let still_same_flow = guard.pending.as_ref().is_some_and(|p| p.flow_id == flow_id);
                if !still_same_flow {
                    // Disconnected or superseded while the poll was in flight: drop token safely.
                    flight_guard.disarm();
                    return Ok(false);
                }
                match user_res {
                    Ok(user) => {
                        let stored = vault::store_agent_token(
                            &self.office,
                            &user.login,
                            user.id,
                            &connected_at,
                            token.as_str(),
                        );
                        // GitHub already consumed the device_code, so clear `pending` in both
                        // outcomes and disarm the flight guard only after updating state.
                        guard.pending = None;
                        flight_guard.disarm();
                        match stored {
                            Ok(()) => {
                                guard.last_error = None;
                                self.change_counter.fetch_add(1, Ordering::AcqRel);
                                Ok(true)
                            }
                            Err(err) => {
                                guard.last_error = Some(GitHubConnectionError::Failed);
                                Err(err)
                            }
                        }
                    }
                    Err(_) => {
                        guard.pending = None;
                        guard.last_error = Some(GitHubConnectionError::Failed);
                        flight_guard.disarm();
                        Ok(false)
                    }
                }
            }
            Ok(DevicePollOutcome::AuthorizationPending) => {
                self.finish_pending_poll(&mut flight_guard, flow_id, None);
                Ok(false)
            }
            Ok(DevicePollOutcome::SlowDown { next_interval_secs }) => {
                self.finish_pending_poll(&mut flight_guard, flow_id, Some(next_interval_secs));
                Ok(false)
            }
            Ok(DevicePollOutcome::ExpiredToken) => {
                self.fail_pending_poll(&mut flight_guard, flow_id, GitHubConnectionError::Expired);
                Ok(false)
            }
            Ok(DevicePollOutcome::AccessDenied) => {
                self.fail_pending_poll(&mut flight_guard, flow_id, GitHubConnectionError::Denied);
                Ok(false)
            }
            Ok(DevicePollOutcome::Failed(_)) => {
                self.fail_pending_poll(&mut flight_guard, flow_id, GitHubConnectionError::Failed);
                Ok(false)
            }
            Err(_) => {
                // Transient transport/timeout error: push next_poll_at forward and allow retry.
                self.finish_pending_poll(&mut flight_guard, flow_id, None);
                Ok(false)
            }
        }
    }

    fn finish_pending_poll(
        &self,
        flight_guard: &mut PollFlightGuard<'_>,
        flow_id: u64,
        new_interval: Option<u64>,
    ) {
        let now = self.clock.now();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        flight_guard.disarm();
        if let Some(pending) = guard.pending.as_mut() {
            if pending.flow_id == flow_id {
                pending.poll_in_flight = false;
                if let Some(interval) = new_interval {
                    pending.interval_secs =
                        interval.clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
                }
                pending.next_poll_at = now + Duration::from_secs(pending.interval_secs);
            }
        }
    }

    fn fail_pending_poll(
        &self,
        flight_guard: &mut PollFlightGuard<'_>,
        flow_id: u64,
        err: GitHubConnectionError,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        flight_guard.disarm();
        if guard.pending.as_ref().is_some_and(|p| p.flow_id == flow_id) {
            guard.pending = None;
            guard.last_error = Some(err);
        }
    }

    fn snapshot_view(&self, caller_id: &str) -> Result<AccountView, ApiError> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pending) = &guard.pending {
            let details = (pending.initiator_member_id == caller_id).then(|| PendingDeviceFlow {
                user_code: pending.user_code.clone(),
                verification_uri: pending.verification_uri.clone(),
                expires_at: pending.expires_at.clone(),
            });
            return Ok(AccountView {
                state: GitHubConnectionState::Pending,
                login: None,
                connected_at: None,
                pending: details,
                last_error: None,
            });
        }
        if let Some(meta) = vault::load_agent_metadata(&self.office)? {
            return Ok(AccountView {
                state: GitHubConnectionState::Connected,
                login: Some(meta.login),
                connected_at: Some(meta.connected_at),
                pending: None,
                last_error: guard.last_error,
            });
        }
        Ok(AccountView {
            state: GitHubConnectionState::Disconnected,
            login: None,
            connected_at: None,
            pending: None,
            last_error: guard.last_error,
        })
    }

    fn require_hq_for_start(&self) -> Result<(), ApiError> {
        match self.office.is_hq() {
            Ok(true) => Ok(()),
            Ok(false) => Err(
                ApiError::new(ErrorCode::InvalidRequest, "connect at HQ").with_hint(
                    "Run `agentic-org github connect` against the organization's HQ office.",
                ),
            ),
            Err(_) => Err(ApiError::new(
                ErrorCode::StorageError,
                "could not verify office role",
            )),
        }
    }

    fn require_owner(&self, caller_id: &str) -> Result<(), ApiError> {
        let auth = self
            .office
            .caller_authority(caller_id)
            .map_err(|_| ApiError::new(ErrorCode::NotAuthorized, "could not verify caller role"))?;
        if auth.active && auth.is_person && auth.is_owner {
            Ok(())
        } else {
            Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "only the organization owner may connect or disconnect the GitHub agent account",
            ))
        }
    }

    fn require_active_person(&self, caller_id: &str) -> Result<(), ApiError> {
        let auth = self
            .office
            .caller_authority(caller_id)
            .map_err(|_| ApiError::new(ErrorCode::NotAuthorized, "could not verify caller role"))?;
        if auth.active && auth.is_person {
            Ok(())
        } else {
            Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "only an active organization person may inspect GitHub connection status",
            ))
        }
    }
}

fn map_github_error(err: &GitHubError) -> ApiError {
    match err {
        GitHubError::Timeout => ApiError::new(ErrorCode::Timeout, "GitHub request timed out"),
        GitHubError::InvalidConfig(_) | GitHubError::InvalidEndpoint(_) => ApiError::new(
            ErrorCode::InvalidRequest,
            "GitHub request configuration was rejected",
        ),
        GitHubError::NotFound | GitHubError::Transport(_) => ApiError::new(
            ErrorCode::Unavailable,
            "could not reach GitHub for device authorization",
        ),
    }
}

fn format_rfc3339_ms_or_fallback(epoch_ms: u64) -> String {
    org_proto::format_rfc3339_ms(epoch_ms).unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into())
}

fn internal_error(id: u64) -> Response {
    Response::error(
        id,
        ApiError::new(ErrorCode::StorageError, "could not encode response"),
    )
}

#[cfg(test)]
mod tests;
