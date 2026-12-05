//! Unit tests for `agentic-org provider enroll` (`TASK-424`): key/id resolution, interactive
//! device-flow polling, echo-off terminal and piped stdin submission, cancellation cleanup,
//! authorization failure propagation, and strict secret redaction across output and errors.

use std::collections::VecDeque;
use std::time::Duration;

use org_proto::providers::{ProviderConnectionListResult, ProviderConnectionView};
use org_proto::sessions::{
    EnrollmentSessionView, EnrollmentState, ProviderCredentialStatusParams, ProviderCredentialView,
    ProviderEnrollmentCancelParams, ProviderEnrollmentStartParams, ProviderEnrollmentStatusParams,
    ProviderEnrollmentSubmitParams,
};
use org_proto::{ApiError, ErrorCode};
use zeroize::Zeroizing;

use super::{enroll_over_rpc, EnrollRpc, EnrollSecretSource};
use crate::cli_error::{HostCliError, HostCliErrorKind};

fn sample_connection(id: &str, key: &str, provider_type: &str) -> ProviderConnectionView {
    ProviderConnectionView {
        id: id.into(),
        key: key.into(),
        name: format!("{key} connection"),
        provider_type: provider_type.into(),
        auth_mode: "subscription_cli".into(),
        subscription_identity: None,
        runtime_driver: "agy".into(),
        endpoint_url: None,
        max_concurrent_turns: 4,
        enabled: true,
        archived: false,
        revision: 1,
        created_at: "2026-12-04T10:00:00.000Z".into(),
        updated_at: "2026-12-04T10:00:00.000Z".into(),
    }
}

fn view(
    login_id: &str,
    connection_id: &str,
    provider: &str,
    state: EnrollmentState,
    auth_url: Option<&str>,
    device_code: Option<&str>,
    message: Option<&str>,
) -> EnrollmentSessionView {
    EnrollmentSessionView {
        login_id: login_id.into(),
        connection_id: connection_id.into(),
        provider: provider.into(),
        state,
        auth_url: auth_url.map(str::to_owned),
        device_code: device_code.map(str::to_owned),
        expires_at: "2026-12-04T12:00:00.000Z".into(),
        message: message.map(str::to_owned),
    }
}

struct FakeEnrollRpc {
    connections: Vec<ProviderConnectionView>,
    start_res: Option<Result<EnrollmentSessionView, ApiError>>,
    polls: VecDeque<Result<EnrollmentSessionView, ApiError>>,
    submit_res: Option<Result<EnrollmentSessionView, ApiError>>,
    cred_status: Option<Result<ProviderCredentialView, ApiError>>,
    submitted_codes: Vec<String>,
    cancelled: Vec<(String, String)>,
    seen_office_ids: Vec<(&'static str, Option<String>)>,
}

impl FakeEnrollRpc {
    fn new(connections: Vec<ProviderConnectionView>) -> Self {
        Self {
            connections,
            start_res: None,
            polls: VecDeque::new(),
            submit_res: None,
            cred_status: Some(Ok(ProviderCredentialView {
                connection_id: "conn-1".into(),
                office_id: "office-hq-1".into(),
                enrolled: true,
                enrolled_at: Some("2026-12-04T11:00:00.000Z".into()),
                expires_at: None,
                account_hint: Some("google-cli-enrolled".into()),
            })),
            submitted_codes: Vec::new(),
            cancelled: Vec::new(),
            seen_office_ids: Vec::new(),
        }
    }
}

impl EnrollRpc for FakeEnrollRpc {
    fn list_connections(
        &mut self,
        _include_archived: bool,
    ) -> Result<Result<ProviderConnectionListResult, ApiError>, HostCliError> {
        Ok(Ok(ProviderConnectionListResult {
            connections: self.connections.clone(),
        }))
    }

    fn enrollment_start(
        &mut self,
        params: &ProviderEnrollmentStartParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.seen_office_ids
            .push(("start", params.office_id.clone()));
        Ok(self.start_res.take().expect("start_res configured"))
    }

    fn enrollment_status(
        &mut self,
        params: &ProviderEnrollmentStatusParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.seen_office_ids
            .push(("status", params.office_id.clone()));
        Ok(self.polls.pop_front().expect("poll response configured"))
    }

    fn enrollment_submit(
        &mut self,
        params: &ProviderEnrollmentSubmitParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.seen_office_ids
            .push(("submit", params.office_id.clone()));
        self.submitted_codes.push(params.code.clone());
        Ok(self.submit_res.take().expect("submit_res configured"))
    }

    fn enrollment_cancel(
        &mut self,
        params: &ProviderEnrollmentCancelParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        self.seen_office_ids
            .push(("cancel", params.office_id.clone()));
        self.cancelled
            .push((params.connection_id.clone(), params.login_id.clone()));
        Ok(Ok(view(
            &params.login_id,
            &params.connection_id,
            "google",
            EnrollmentState::Cancelled,
            None,
            None,
            Some("Enrollment cancelled."),
        )))
    }

    fn credential_status(
        &mut self,
        params: &ProviderCredentialStatusParams,
    ) -> Result<Result<ProviderCredentialView, ApiError>, HostCliError> {
        self.seen_office_ids
            .push(("credential_status", params.office_id.clone()));
        Ok(self.cred_status.take().expect("cred_status configured"))
    }
}

#[test]
fn resolves_connection_by_key_submits_stdin_secret_and_never_echoes_secret() {
    let secret = "sk-ant-super-secret-value-1234567890";
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection("conn-1", "agy-main", "google")]);
    rpc.start_res = Some(Ok(view(
        "enroll-abc",
        "conn-1",
        "google",
        EnrollmentState::AwaitingCode,
        Some("https://antigravity.google/auth"),
        None,
        Some("Authenticate with Antigravity (agy) and paste the returned code."),
    )));
    rpc.submit_res = Some(Ok(view(
        "enroll-abc",
        "conn-1",
        "google",
        EnrollmentState::Completed,
        None,
        None,
        Some("Provider credential enrolled and wrapped."),
    )));

    let mut stderr = Vec::new();
    let enrolled = enroll_over_rpc(
        &mut rpc,
        "agy-main",
        None,
        EnrollSecretSource::Stdin(Zeroizing::new(format!("  {secret}\n"))),
        &mut stderr,
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap();

    assert_eq!(rpc.submitted_codes, vec![secret]);
    assert!(rpc.cancelled.is_empty());
    assert_eq!(enrolled.connection_id, "conn-1");
    assert_eq!(enrolled.connection_key, "agy-main");
    assert_eq!(enrolled.office_id, "office-hq-1");
    assert!(enrolled.enrolled);
    assert_eq!(
        enrolled.account_hint.as_deref(),
        Some("google-cli-enrolled")
    );

    let prompt_text = String::from_utf8(stderr).unwrap();
    let json_text = serde_json::to_string(&enrolled).unwrap();
    assert!(prompt_text.contains("https://antigravity.google/auth"));
    assert!(!prompt_text.contains(secret));
    assert!(!json_text.contains(secret));
}

#[test]
fn interactive_device_flow_prints_url_and_code_polls_and_completes() {
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection("conn-1", "codex-team", "openai")]);
    rpc.start_res = Some(Ok(view(
        "enroll-dev",
        "conn-1",
        "openai",
        EnrollmentState::PendingBrowser,
        Some("https://auth.openai.com/codex/device"),
        Some("ABCD-1234"),
        Some("Enter the device code at the OpenAI authorization page."),
    )));
    rpc.polls.push_back(Ok(view(
        "enroll-dev",
        "conn-1",
        "openai",
        EnrollmentState::PendingBrowser,
        Some("https://auth.openai.com/codex/device"),
        Some("ABCD-1234"),
        Some("Enter the device code at the OpenAI authorization page."),
    )));
    rpc.polls.push_back(Ok(view(
        "enroll-dev",
        "conn-1",
        "openai",
        EnrollmentState::Completed,
        None,
        None,
        Some("Enrolled."),
    )));

    let mut asked = false;
    let mut ask = |_label: &str| -> Result<Zeroizing<String>, HostCliError> {
        asked = true;
        Ok(Zeroizing::new("unused".into()))
    };
    let mut stderr = Vec::new();
    let enrolled = enroll_over_rpc(
        &mut rpc,
        "conn-1",
        None,
        EnrollSecretSource::Terminal(&mut ask),
        &mut stderr,
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap();

    assert!(!asked, "device-flow completion should not prompt for code");
    assert!(rpc.submitted_codes.is_empty());
    assert!(enrolled.enrolled);
    let prompt_text = String::from_utf8(stderr).unwrap();
    assert_eq!(
        prompt_text
            .matches("https://auth.openai.com/codex/device")
            .count(),
        1,
        "prompt URL must not be spammed on every poll"
    );
    assert!(prompt_text.contains("Device code: ABCD-1234"));
}

#[test]
fn pending_browser_transitioning_to_awaiting_code_prompts_terminal_and_submits() {
    let secret = "codex-token-secret-xyz";
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection("conn-1", "codex-team", "openai")]);
    rpc.start_res = Some(Ok(view(
        "enroll-dev",
        "conn-1",
        "openai",
        EnrollmentState::PendingBrowser,
        Some("https://auth.openai.com/codex/device"),
        Some("EF90-1234"),
        Some("Enter the device code or paste the issued token."),
    )));
    rpc.polls.push_back(Ok(view(
        "enroll-dev",
        "conn-1",
        "openai",
        EnrollmentState::AwaitingCode,
        Some("https://auth.openai.com/codex/device"),
        Some("EF90-1234"),
        Some("Waiting for pasted authorization code."),
    )));
    rpc.submit_res = Some(Ok(view(
        "enroll-dev",
        "conn-1",
        "openai",
        EnrollmentState::Completed,
        None,
        None,
        Some("Completed."),
    )));

    let mut ask = |_label: &str| Ok(Zeroizing::new(secret.to_owned()));
    let mut stderr = Vec::new();
    let enrolled = enroll_over_rpc(
        &mut rpc,
        "codex-team",
        None,
        EnrollSecretSource::Terminal(&mut ask),
        &mut stderr,
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap();

    assert_eq!(rpc.submitted_codes, vec![secret]);
    assert!(enrolled.enrolled);
    let out = String::from_utf8(stderr).unwrap();
    assert!(!out.contains(secret));
}

#[test]
fn cancelling_prompt_or_failed_submit_cancels_active_enrollment_session() {
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection(
        "conn-1",
        "claude-team",
        "anthropic",
    )]);
    rpc.start_res = Some(Ok(view(
        "enroll-cancel-me",
        "conn-1",
        "anthropic",
        EnrollmentState::AwaitingCode,
        Some("https://claude.ai/oauth/authorize"),
        None,
        None,
    )));
    let mut ask = |_label: &str| Err(HostCliError::cancelled());
    let mut stderr = Vec::new();
    let err = enroll_over_rpc(
        &mut rpc,
        "claude-team",
        None,
        EnrollSecretSource::Terminal(&mut ask),
        &mut stderr,
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(err.kind, HostCliErrorKind::Cancelled);
    assert_eq!(
        rpc.cancelled,
        vec![("conn-1".into(), "enroll-cancel-me".into())]
    );

    // Submit error (e.g. bad characters) also cancels so no 15-min lock lingers, and never echoes input.
    let bad_secret = "bad\"secret\"with-quotes";
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection(
        "conn-1",
        "claude-team",
        "anthropic",
    )]);
    rpc.start_res = Some(Ok(view(
        "enroll-bad-submit",
        "conn-1",
        "anthropic",
        EnrollmentState::AwaitingCode,
        None,
        None,
        None,
    )));
    rpc.submit_res = Some(Err(ApiError::new(
        ErrorCode::InvalidRequest,
        "enrollment code contains disallowed characters",
    )));
    let err = enroll_over_rpc(
        &mut rpc,
        "claude-team",
        None,
        EnrollSecretSource::Stdin(Zeroizing::new(bad_secret.into())),
        &mut Vec::new(),
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(err.code, Some(ErrorCode::InvalidRequest));
    assert!(!err.message.contains(bad_secret));
    assert_eq!(
        rpc.cancelled,
        vec![("conn-1".into(), "enroll-bad-submit".into())]
    );
}

#[test]
fn non_owner_authorization_and_unknown_connection_fail_closed() {
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection("conn-1", "agy-main", "google")]);
    let missing = enroll_over_rpc(
        &mut rpc,
        "does-not-exist",
        None,
        EnrollSecretSource::Unavailable("no terminal"),
        &mut Vec::new(),
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(missing.code, Some(ErrorCode::NotFound));

    rpc.start_res = Some(Err(ApiError::new(
        ErrorCode::NotAuthorized,
        "owner authority required",
    )));
    let unauth = enroll_over_rpc(
        &mut rpc,
        "agy-main",
        None,
        EnrollSecretSource::Stdin(Zeroizing::new("secret".into())),
        &mut Vec::new(),
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(unauth.kind, HostCliErrorKind::Auth);
    assert_eq!(unauth.code, Some(ErrorCode::NotAuthorized));
}

#[test]
fn forwards_target_satellite_office_id_on_every_enrollment_rpc() {
    let sat_id = "0193a5c0-0000-7000-8000-000000000009";
    let mut rpc = FakeEnrollRpc::new(vec![sample_connection("conn-1", "codex-team", "openai")]);
    rpc.cred_status = Some(Ok(ProviderCredentialView {
        connection_id: "conn-1".into(),
        office_id: sat_id.into(),
        enrolled: true,
        enrolled_at: Some("2026-12-05T05:00:00.000Z".into()),
        expires_at: None,
        account_hint: Some("openai-cli-enrolled".into()),
    }));
    rpc.start_res = Some(Ok(view(
        "enroll-sat",
        "conn-1",
        "openai",
        EnrollmentState::PendingBrowser,
        Some("https://auth.openai.com/codex/device"),
        Some("SAT1-2345"),
        None,
    )));
    rpc.polls.push_back(Ok(view(
        "enroll-sat",
        "conn-1",
        "openai",
        EnrollmentState::AwaitingCode,
        None,
        None,
        None,
    )));
    rpc.submit_res = Some(Ok(view(
        "enroll-sat",
        "conn-1",
        "openai",
        EnrollmentState::Completed,
        None,
        None,
        None,
    )));

    let mut ask = |_label: &str| Ok(Zeroizing::new("sat-secret-code-123".to_owned()));
    let enrolled = enroll_over_rpc(
        &mut rpc,
        "codex-team",
        Some(sat_id),
        EnrollSecretSource::Terminal(&mut ask),
        &mut Vec::new(),
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(enrolled.office_id, sat_id);
    assert_eq!(
        rpc.seen_office_ids,
        vec![
            ("start", Some(sat_id.into())),
            ("status", Some(sat_id.into())),
            ("submit", Some(sat_id.into())),
            ("credential_status", Some(sat_id.into())),
        ]
    );

    // Best-effort cancel on failure also forwards target office_id.
    let mut rpc_cancel = FakeEnrollRpc::new(vec![sample_connection(
        "conn-1",
        "claude-team",
        "anthropic",
    )]);
    rpc_cancel.start_res = Some(Ok(view(
        "enroll-sat-cancel",
        "conn-1",
        "anthropic",
        EnrollmentState::AwaitingCode,
        None,
        None,
        None,
    )));
    let mut cancel_ask = |_label: &str| Err(HostCliError::cancelled());
    let err = enroll_over_rpc(
        &mut rpc_cancel,
        "claude-team",
        Some(sat_id),
        EnrollSecretSource::Terminal(&mut cancel_ask),
        &mut Vec::new(),
        Duration::ZERO,
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(err.kind, HostCliErrorKind::Cancelled);
    assert_eq!(
        rpc_cancel.seen_office_ids,
        vec![
            ("start", Some(sat_id.into())),
            ("cancel", Some(sat_id.into())),
        ]
    );
}
