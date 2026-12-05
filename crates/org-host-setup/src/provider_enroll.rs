//! Operator CLI credential enrollment (`TASK-424`, `ADR-0032`):
//! `agentic-org provider enroll --connection <key|id>` over a single grant-bound host office
//! channel, using the exact same `provider.enrollment_*` and `provider.credential_status`
//! office RPCs as the web enrollment route.
//!
//! Security invariants:
//! - Secrets are never accepted via argv or environment variables.
//! - Secrets enter only via echo-off terminal prompt or bounded stdin, wrapped in `Zeroizing`.
//! - Submitted request buffers are zeroized immediately after writing to the channel.
//! - Cancelled/failed enrollments best-effort call `provider.enrollment_cancel` to wipe the
//!   office's `0700` temp directory immediately.
//! - Returned [`ProviderEnrolled`] metadata contains only redacted custody fields.

use std::io::Write;
use std::time::{Duration, Instant};

use org_host_control::SessionHandle;
use org_proto::providers::{
    ProviderConnectionList, ProviderConnectionListParams, ProviderConnectionListResult,
    ProviderConnectionView,
};
use org_proto::sessions::{
    EnrollmentSessionView, EnrollmentState, ProviderCredentialStatus,
    ProviderCredentialStatusParams, ProviderCredentialView, ProviderEnrollmentCancel,
    ProviderEnrollmentCancelParams, ProviderEnrollmentStart, ProviderEnrollmentStartParams,
    ProviderEnrollmentStatus, ProviderEnrollmentStatusParams, ProviderEnrollmentSubmit,
    ProviderEnrollmentSubmitParams,
};
use org_proto::{ApiError, ErrorCode};
use serde::Serialize;
use zeroize::{Zeroize, Zeroizing};

use super::cli_session::{connect_cli_session, end_session, Target};
use super::project_command::OfficeSession;
use super::wire::registered;
use crate::cli_error::{office_refused, HostCliError, HostCliErrorKind};
use org_host::human::Wire;

/// Default poll interval while waiting for interactive browser/device-flow completion.
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Hard upper bound for CLI waiting (matches the office's 15-minute enrollment TTL).
const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(15 * 60);

/// Input for `agentic-org provider enroll`.
#[derive(Debug, Clone)]
pub struct ProviderEnrollInput<'a> {
    pub org_id: Option<&'a str>,
    pub office_id: Option<&'a str>,
    pub connection: &'a str,
}

/// How the operator CLI supplies a credential/authorization code when the enrollment flow asks
/// for one. Never comes from argv or environment variables.
pub enum EnrollSecretSource<'a> {
    /// Piped on standard input (non-TTY), bounded and zeroized on drop.
    Stdin(Zeroizing<String>),
    /// Interactive echo-off terminal prompt callback.
    Terminal(&'a mut dyn FnMut(&str) -> Result<Zeroizing<String>, HostCliError>),
    /// Non-interactive invocation with no piped stdin (e.g. `--no-input` / `--json` on a TTY).
    Unavailable(&'static str),
}

/// Redacted confirmation returned by `agentic-org provider enroll`. Never carries secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderEnrolled {
    pub connection_id: String,
    pub connection_key: String,
    pub provider: String,
    pub office_id: String,
    pub enrolled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enrolled_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_hint: Option<String>,
}

/// Narrow office-channel seam for deterministic unit testing of every enrollment state path.
pub(crate) trait EnrollRpc {
    fn list_connections(
        &mut self,
        include_archived: bool,
    ) -> Result<Result<ProviderConnectionListResult, ApiError>, HostCliError>;
    fn enrollment_start(
        &mut self,
        params: &ProviderEnrollmentStartParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError>;
    fn enrollment_status(
        &mut self,
        params: &ProviderEnrollmentStatusParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError>;
    fn enrollment_submit(
        &mut self,
        params: &ProviderEnrollmentSubmitParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError>;
    fn enrollment_cancel(
        &mut self,
        params: &ProviderEnrollmentCancelParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError>;
    fn credential_status(
        &mut self,
        params: &ProviderCredentialStatusParams,
    ) -> Result<Result<ProviderCredentialView, ApiError>, HostCliError>;
}

struct LiveEnrollRpc<'a> {
    office: &'a mut OfficeSession,
    wire: &'a mut Wire,
    session: &'a SessionHandle,
}

impl EnrollRpc for LiveEnrollRpc<'_> {
    fn list_connections(
        &mut self,
        include_archived: bool,
    ) -> Result<Result<ProviderConnectionListResult, ApiError>, HostCliError> {
        self.office.call::<ProviderConnectionList>(
            self.wire,
            self.session,
            &ProviderConnectionListParams { include_archived },
        )
    }

    fn enrollment_start(
        &mut self,
        params: &ProviderEnrollmentStartParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.office
            .call::<ProviderEnrollmentStart>(self.wire, self.session, params)
    }

    fn enrollment_status(
        &mut self,
        params: &ProviderEnrollmentStatusParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.office
            .call::<ProviderEnrollmentStatus>(self.wire, self.session, params)
    }

    fn enrollment_submit(
        &mut self,
        params: &ProviderEnrollmentSubmitParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.office
            .call::<ProviderEnrollmentSubmit>(self.wire, self.session, params)
    }

    fn enrollment_cancel(
        &mut self,
        params: &ProviderEnrollmentCancelParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.office
            .call::<ProviderEnrollmentCancel>(self.wire, self.session, params)
    }

    fn credential_status(
        &mut self,
        params: &ProviderCredentialStatusParams,
    ) -> Result<Result<ProviderCredentialView, ApiError>, HostCliError> {
        self.office
            .call::<ProviderCredentialStatus>(self.wire, self.session, params)
    }
}

/// `agentic-org provider enroll --connection <key|id>`: signs in once, opens one office channel,
/// runs the office vault enrollment flow, and returns redacted custody metadata.
pub fn provider_enroll(
    instance_name: Option<&str>,
    login: Option<&str>,
    input: &ProviderEnrollInput<'_>,
    secret_source: EnrollSecretSource<'_>,
    prompt_out: &mut dyn Write,
) -> Result<ProviderEnrolled, HostCliError> {
    let conn_ref = input.connection.trim();
    if conn_ref.is_empty() {
        return Err(HostCliError::usage(
            "provider connection key or ID cannot be empty",
        ));
    }
    let target_office_id = match input.office_id.map(str::trim) {
        Some("") => return Err(HostCliError::usage("office ID cannot be empty")),
        other => other,
    };
    let (_, id, socket) = registered(&org_host::human::paths(instance_name)?, instance_name)?;
    let target = Target {
        socket: &socket,
        instance_id: &id,
        name: instance_name,
    };
    let (mut wire, session) =
        connect_cli_session(&target, login, &mut org_host::human::password, prompt_out)?;
    let answer = (|| {
        // When targeting a specific office (e.g. a remote satellite), connect via HQ when present
        // on this host so HQ proxies the owner-authorized enrollment RPCs over mTLS (`ENROLL-2`);
        // fall back to opening the local office directly when running on a satellite-only host.
        let mut office = if let Some(requested_office) = target_office_id {
            match OfficeSession::open_hq(&mut wire, &session, input.org_id) {
                Ok(hq) => hq,
                Err(err) if err.kind == HostCliErrorKind::Refused && err.code.is_none() => {
                    OfficeSession::open_for_office(
                        &mut wire,
                        &session,
                        input.org_id,
                        Some(requested_office),
                    )?
                }
                Err(err) => return Err(err),
            }
        } else {
            OfficeSession::open_for_office(&mut wire, &session, input.org_id, None)?
        };
        let mut rpc = LiveEnrollRpc {
            office: &mut office,
            wire: &mut wire,
            session: &session,
        };
        enroll_over_rpc(
            &mut rpc,
            conn_ref,
            target_office_id,
            secret_source,
            prompt_out,
            DEFAULT_POLL_INTERVAL,
            DEFAULT_MAX_WAIT,
        )
    })();
    end_session(&mut wire, &session);
    answer
}

#[derive(Default)]
struct PromptState {
    last_url: Option<String>,
    last_code: Option<String>,
    last_message: Option<String>,
}

impl PromptState {
    fn emit(&mut self, view: &EnrollmentSessionView, out: &mut dyn Write) {
        if let Some(url) = &view.auth_url {
            if self.last_url.as_deref() != Some(url.as_str()) {
                let _ = writeln!(out, "Authorization URL: {url}");
                self.last_url = Some(url.clone());
            }
        }
        if let Some(code) = &view.device_code {
            if self.last_code.as_deref() != Some(code.as_str()) {
                let _ = writeln!(out, "Device code: {code}");
                self.last_code = Some(code.clone());
            }
        }
        if let Some(msg) = &view.message {
            if self.last_message.as_deref() != Some(msg.as_str()) {
                let _ = writeln!(out, "{msg}");
                self.last_message = Some(msg.clone());
            }
        }
        let _ = out.flush();
    }
}

fn resolve_connection(
    rpc: &mut dyn EnrollRpc,
    conn_ref: &str,
) -> Result<ProviderConnectionView, HostCliError> {
    let listed = rpc
        .list_connections(false)?
        .map_err(|err| office_refused("listing provider connections", &err))?;
    if let Some(by_id) = listed.connections.iter().find(|c| c.id == conn_ref) {
        return Ok(by_id.clone());
    }
    let mut by_key: Vec<&ProviderConnectionView> = listed
        .connections
        .iter()
        .filter(|c| c.key == conn_ref)
        .collect();
    match by_key.len() {
        1 => Ok(by_key.remove(0).clone()),
        0 => Err(HostCliError::refused(
            ErrorCode::NotFound,
            format!("provider connection `{conn_ref}` not found"),
        )
        .with_help("list active connections with `agentic-org provider list`")),
        _ => Err(HostCliError::usage(format!(
            "provider connection key `{conn_ref}` matched multiple connections; pass the connection ID"
        ))),
    }
}

fn cancel_best_effort(
    rpc: &mut dyn EnrollRpc,
    connection_id: &str,
    login_id: &str,
    target_office_id: Option<&str>,
) {
    let Ok(command_id) = org_host::ids::uuid_v7() else {
        return;
    };
    let _ = rpc.enrollment_cancel(&ProviderEnrollmentCancelParams {
        command_id,
        connection_id: connection_id.to_owned(),
        login_id: login_id.to_owned(),
        office_id: target_office_id.map(str::to_owned),
    });
}

fn finish_enrolled(
    rpc: &mut dyn EnrollRpc,
    conn: &ProviderConnectionView,
    provider: String,
    target_office_id: Option<&str>,
) -> Result<ProviderEnrolled, HostCliError> {
    let status = rpc
        .credential_status(&ProviderCredentialStatusParams {
            connection_id: conn.id.clone(),
            office_id: target_office_id.map(str::to_owned),
        })?
        .map_err(|err| office_refused("reading enrolled credential status", &err))?;
    Ok(ProviderEnrolled {
        connection_id: conn.id.clone(),
        connection_key: conn.key.clone(),
        provider,
        office_id: status.office_id,
        enrolled: status.enrolled,
        enrolled_at: status.enrolled_at,
        expires_at: status.expires_at,
        account_hint: status.account_hint,
    })
}

fn fail_terminal(view: &EnrollmentSessionView) -> HostCliError {
    match view.state {
        EnrollmentState::Cancelled => HostCliError::cancelled(),
        EnrollmentState::Expired => HostCliError::refused(
            ErrorCode::Expired,
            view.message
                .clone()
                .unwrap_or_else(|| "provider enrollment session expired".to_owned()),
        ),
        EnrollmentState::Failed => HostCliError::refused(
            None,
            view.message
                .clone()
                .unwrap_or_else(|| "provider credential enrollment failed".to_owned()),
        ),
        _ => HostCliError::runtime("unexpected provider enrollment state"),
    }
}

pub(crate) fn enroll_over_rpc(
    rpc: &mut dyn EnrollRpc,
    conn_ref: &str,
    target_office_id: Option<&str>,
    mut secret_source: EnrollSecretSource<'_>,
    prompt_out: &mut dyn Write,
    poll_interval: Duration,
    max_wait: Duration,
) -> Result<ProviderEnrolled, HostCliError> {
    let conn = resolve_connection(rpc, conn_ref)?;
    let start_cmd_id =
        org_host::ids::uuid_v7().map_err(|_| "could not generate enrollment command ID")?;
    let mut view = rpc
        .enrollment_start(&ProviderEnrollmentStartParams {
            command_id: start_cmd_id,
            connection_id: conn.id.clone(),
            provider: None,
            office_id: target_office_id.map(str::to_owned),
        })?
        .map_err(|err| office_refused("starting provider enrollment", &err))?;

    let mut prompts = PromptState::default();
    prompts.emit(&view, prompt_out);

    let started = Instant::now();
    // Wait for interactive browser/device-code flows unless a piped stdin credential was
    // supplied directly (which can be submitted immediately).
    while view.state == EnrollmentState::PendingBrowser {
        if matches!(secret_source, EnrollSecretSource::Stdin(_)) {
            break;
        }
        if started.elapsed() >= max_wait {
            cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
            return Err(HostCliError::refused(
                ErrorCode::Expired,
                "provider enrollment timed out waiting for browser authorization",
            ));
        }
        if !poll_interval.is_zero() {
            std::thread::sleep(poll_interval);
        }
        view = match rpc.enrollment_status(&ProviderEnrollmentStatusParams {
            connection_id: conn.id.clone(),
            login_id: view.login_id.clone(),
            office_id: target_office_id.map(str::to_owned),
        }) {
            Ok(Ok(next)) => next,
            Ok(Err(err)) => {
                cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
                return Err(office_refused("polling provider enrollment", &err));
            }
            Err(err) => {
                cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
                return Err(err);
            }
        };
        prompts.emit(&view, prompt_out);
    }

    match view.state {
        EnrollmentState::Completed => {
            return finish_enrolled(rpc, &conn, view.provider, target_office_id)
        }
        EnrollmentState::AwaitingCode | EnrollmentState::PendingBrowser => {}
        _ => return Err(fail_terminal(&view)),
    }

    // Collect the credential from piped stdin or echo-off terminal prompt.
    let secret = match &mut secret_source {
        EnrollSecretSource::Stdin(s) => Zeroizing::new(s.trim().to_owned()),
        EnrollSecretSource::Terminal(ask) => {
            match ask("Paste credential or authorization code: ") {
                Ok(raw) => Zeroizing::new(raw.trim().to_owned()),
                Err(err) => {
                    cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
                    return Err(err);
                }
            }
        }
        EnrollSecretSource::Unavailable(why) => {
            cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
            return Err(
                HostCliError::usage(format!("a provider credential is needed and {why}"))
                    .with_help("pipe the credential on stdin or run interactively in a terminal"),
            );
        }
    };
    if secret.is_empty() {
        cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
        return Err(HostCliError::usage("provider credential cannot be empty"));
    }

    let submit_cmd_id =
        org_host::ids::uuid_v7().map_err(|_| "could not generate enrollment submit ID")?;
    let mut submit_params = ProviderEnrollmentSubmitParams {
        command_id: submit_cmd_id,
        connection_id: conn.id.clone(),
        login_id: view.login_id.clone(),
        code: (*secret).clone(),
        office_id: target_office_id.map(str::to_owned),
    };
    let submitted = rpc.enrollment_submit(&submit_params);
    submit_params.code.zeroize();
    drop(secret);

    view = match submitted {
        Ok(Ok(next)) => next,
        Ok(Err(err)) => {
            cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
            return Err(office_refused("submitting provider credential", &err));
        }
        Err(err) => {
            cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
            return Err(err);
        }
    };
    prompts.emit(&view, prompt_out);

    while view.state == EnrollmentState::PendingBrowser {
        if started.elapsed() >= max_wait {
            cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
            return Err(HostCliError::refused(
                ErrorCode::Expired,
                "provider enrollment timed out waiting for completion",
            ));
        }
        if !poll_interval.is_zero() {
            std::thread::sleep(poll_interval);
        }
        view = match rpc.enrollment_status(&ProviderEnrollmentStatusParams {
            connection_id: conn.id.clone(),
            login_id: view.login_id.clone(),
            office_id: target_office_id.map(str::to_owned),
        }) {
            Ok(Ok(next)) => next,
            Ok(Err(err)) => {
                cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
                return Err(office_refused("polling provider enrollment", &err));
            }
            Err(err) => {
                cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
                return Err(err);
            }
        };
        prompts.emit(&view, prompt_out);
    }

    if view.state == EnrollmentState::Completed {
        finish_enrolled(rpc, &conn, view.provider, target_office_id)
    } else {
        if view.state == EnrollmentState::AwaitingCode {
            cancel_best_effort(rpc, &conn.id, &view.login_id, target_office_id);
        }
        Err(fail_terminal(&view))
    }
}

#[cfg(test)]
#[path = "provider_enroll_tests.rs"]
mod tests;
