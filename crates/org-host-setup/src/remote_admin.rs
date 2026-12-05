//! Host-admin CLI transport over a saved `agentic-org sign-in --server` HTTPS session
//! (`TASK-462`, building on `TASK-439`).
//!
//! Routes `provider`, `org`, `office`, and `project` commands through the existing authenticated
//! `/api/v1/...` web gateway endpoints when a saved remote session is active (or `--server` is
//! given), reusing the pinned TLS client and private `0600` session store without touching
//! `host.sock`.

use std::time::{Duration, Instant};

use hyper::{Method, StatusCode};
use org_host_control::organization::{
    CreatingOrganization as HostCreatingOrganization, ListResult as OrganizationList,
    OrganizationView, RecoveryState as HostRecoveryState,
};
use org_proto::federation::{
    OfficeInvitationActionResult, OfficeInvitationApproveResult, OfficeInvitationCreateParams,
    OfficeInvitationCreateResult, OfficeInvitationListResult, OfficeRemoveResult,
    OfficeSyncStatusResult,
};
use org_proto::hiring::{
    ModelProfileListResult, ProviderConnectionCreateParams, ProviderConnectionCreateResult,
};
use org_proto::projects::{ProjectListResult, ProjectRecord};
use org_proto::providers::{
    ProviderBindingListResult, ProviderBindingSetParams, ProviderBindingSetResult,
    ProviderConnectionListResult, ProviderConnectionRefreshParams, ProviderConnectionRefreshResult,
};
use org_proto::sessions::{
    EnrollmentSessionView, ProviderCredentialStatusParams, ProviderCredentialView,
    ProviderEnrollmentCancelParams, ProviderEnrollmentStartParams, ProviderEnrollmentStatusParams,
    ProviderEnrollmentSubmitParams,
};
use org_proto::web::{
    organizations::{
        RepositoryRegistration, SelectedOrganizationList, SelectedOrganizationView,
    },
    OfficeList as WebOfficeList, OfficeView, ReadResponse, RecoveryState as WebRecoveryState,
    WebError, WebErrorCode,
};
use org_proto::{ApiError, ErrorCode, ListOfficesResult, OfficeInfo};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::cli_error::HostCliError;
use super::cli_session::CliAuth;
use super::org_command::{OrgCreateInput, OrgCreateOutcome};
use super::project_command::ProjectCreateInput;
use super::provider_enroll::EnrollRpc;
use super::remote_http::RemoteClient;
use super::remote_session::{self, RemoteSession};

const CREATE_POLL_INTERVAL: Duration = Duration::from_millis(150);
const CREATE_WAIT_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct RemoteAdmin {
    client: RemoteClient,
    session: RemoteSession,
}

impl RemoteAdmin {
    /// Resolves a remote HTTPS admin client when the caller selected `--server`/`--tls-pin` or
    /// has a saved remote session (unless `--name` or `--login` explicitly forced local mode).
    pub(crate) fn resolve(auth: &CliAuth<'_>) -> Result<Option<Self>, HostCliError> {
        let has_remote_flag = auth.server.is_some() || auth.tls_pin.is_some();
        if auth.explicit_instance || auth.login.is_some() {
            if has_remote_flag {
                return Err(HostCliError::usage(
                    "--name/--login and --server/--tls-pin cannot be combined",
                ));
            }
            return Ok(None);
        }
        let path = remote_session::default_path()?;
        let Some(session) = remote_session::load(&path)
            .map_err(|err| HostCliError::runtime(format!("could not load remote session: {err}")))?
        else {
            if has_remote_flag {
                return Err(HostCliError::auth("no remote session saved")
                    .with_code(ErrorCode::NotAuthorized)
                    .with_help("Run `agentic-org sign-in --server <origin>` first."));
            }
            return Ok(None);
        };
        let env_pin = std::env::var("AGENTIC_ORG_TLS_PIN").ok();
        let effective_pin = auth
            .tls_pin
            .or_else(|| {
                // Only use env pin if caller passed --server explicitly without --tls-pin;
                // otherwise prefer the pin saved with the session.
                auth.server
                    .is_some()
                    .then_some(env_pin.as_deref())
                    .flatten()
            })
            .or(session.tls_pin.as_deref());
        let client = RemoteClient::new(auth.server.unwrap_or(&session.server), effective_pin)
            .map_err(HostCliError::usage)?;
        if client.origin() != session.server || client.canonical_pin() != session.tls_pin {
            return Err(HostCliError::usage(
                "remote server or TLS pin differs from saved session",
            )
            .with_help("Run `agentic-org sign-in --server <origin>` again."));
        }
        Ok(Some(Self { client, session }))
    }

    pub(crate) fn org_id<'a>(&'a self, explicit: Option<&'a str>) -> Result<&'a str, HostCliError> {
        let org = explicit.unwrap_or(self.session.org_id.as_str());
        check_path_segment("organization ID", org)?;
        Ok(org)
    }

    fn encode(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, HostCliError> {
        serde_json::to_vec(value)
            .map(Zeroizing::new)
            .map_err(|_| HostCliError::runtime("could not encode remote request"))
    }

    fn send_raw(
        &self,
        method: Method,
        path: &str,
        body: Zeroizing<Vec<u8>>,
    ) -> Result<(StatusCode, Vec<u8>), HostCliError> {
        let response = self
            .client
            .request(method, path, body, Some(&self.session))
            .map_err(HostCliError::runtime)?;
        let status = response.status();
        let bytes = self
            .client
            .body(response)
            .map_err(HostCliError::runtime)?
            .to_vec();
        Ok((status, bytes))
    }

    fn call_read<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Zeroizing<Vec<u8>>,
    ) -> Result<T, HostCliError> {
        let (status, bytes) = self.send_raw(method, path, body)?;
        decode_read_response(status, &bytes)
    }

    fn call_office_api<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Zeroizing<Vec<u8>>,
    ) -> Result<Result<T, ApiError>, HostCliError> {
        let (status, bytes) = self.send_raw(method, path, body)?;
        if status == StatusCode::UNAUTHORIZED {
            return Err(session_expired_error());
        }
        let decoded: ReadResponse<T> = serde_json::from_slice(&bytes)
            .map_err(|_| HostCliError::runtime("invalid remote server response"))?;
        match decoded {
            ReadResponse::Result(data) if status.is_success() => Ok(Ok(data)),
            ReadResponse::Error(err) => Ok(Err(ApiError::new(
                web_error_code_to_proto(err.code, status),
                err.message,
            ))),
            _ => Err(HostCliError::runtime("unexpected remote server response")),
        }
    }

    pub(crate) fn provider_create(
        &self,
        org_id: Option<&str>,
        params: &ProviderConnectionCreateParams,
    ) -> Result<ProviderConnectionCreateResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/provider-connections");
        self.call_read(Method::POST, &path, Self::encode(params)?)
    }

    pub(crate) fn provider_list(
        &self,
        org_id: Option<&str>,
        include_archived: bool,
    ) -> Result<ProviderConnectionListResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = if include_archived {
            format!("/api/v1/organizations/{org}/provider-connections?include_archived=true")
        } else {
            format!("/api/v1/organizations/{org}/provider-connections")
        };
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn provider_bind(
        &self,
        org_id: Option<&str>,
        params: &ProviderBindingSetParams,
    ) -> Result<ProviderBindingSetResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/provider-connections/bindings");
        self.call_read(Method::POST, &path, Self::encode(params)?)
    }

    pub(crate) fn provider_refresh(
        &self,
        org_id: Option<&str>,
        params: &ProviderConnectionRefreshParams,
    ) -> Result<ProviderConnectionRefreshResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/provider-connections/refresh");
        self.call_read(Method::POST, &path, Self::encode(params)?)
    }

    pub(crate) fn provider_bindings(
        &self,
        org_id: Option<&str>,
        connection_id: Option<&str>,
    ) -> Result<ProviderBindingListResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = match connection_id {
            Some(conn) => {
                check_path_segment("connection ID", conn)?;
                format!(
                    "/api/v1/organizations/{org}/provider-connections/bindings?connection_id={conn}"
                )
            }
            None => format!("/api/v1/organizations/{org}/provider-connections/bindings"),
        };
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn provider_models(
        &self,
        org_id: Option<&str>,
    ) -> Result<ModelProfileListResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/model-profiles");
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn enroll_rpc<'a>(
        &'a self,
        org_id: Option<&'a str>,
    ) -> Result<RemoteEnrollRpc<'a>, HostCliError> {
        let org = self.org_id(org_id)?;
        Ok(RemoteEnrollRpc {
            remote: self,
            org_id: org.to_owned(),
        })
    }

    pub(crate) fn org_list(&self) -> Result<OrganizationList, HostCliError> {
        let listed: SelectedOrganizationList = self.call_read(
            Method::GET,
            "/api/v1/organizations",
            Zeroizing::new(Vec::new()),
        )?;
        Ok(OrganizationList {
            organizations: listed
                .organizations
                .into_iter()
                .map(selected_org_to_host)
                .collect::<Result<Vec<_>, _>>()?,
            creating: listed
                .creating
                .into_iter()
                .map(|c| HostCreatingOrganization {
                    operation_id: c.operation_id.as_str().to_owned(),
                    name: c.name,
                    slug: c.slug,
                })
                .collect(),
        })
    }

    pub(crate) fn org_create(
        &self,
        input: &OrgCreateInput<'_>,
    ) -> Result<OrgCreateOutcome, HostCliError> {
        let operation_id =
            org_host::ids::uuid_v7().map_err(|_| "no operation ID could be generated")?;
        let body = json!({
            "operation_id": operation_id,
            "name": input.name,
            "slug": input.slug,
            "organization_repository": RepositoryRegistration {
                kind: "remote".to_owned(),
                remote_url: Some(input.repository_remote_url.to_owned()),
                path: None,
                credential_ref: None,
            },
            "state_branch": input.state_branch,
        });
        let (status, bytes) =
            self.send_raw(Method::POST, "/api/v1/organizations", Self::encode(&body)?)?;
        let mut outcome = decode_mutation_outcome::<SelectedOrganizationView>(status, &bytes)?;
        let deadline = Instant::now() + CREATE_WAIT_TIMEOUT;
        while matches!(outcome, RemoteMutation::Accepted) && !input.no_wait {
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(CREATE_POLL_INTERVAL);
            let poll_path = format!("/api/v1/operations/host/{operation_id}");
            let (poll_status, poll_bytes) =
                self.send_raw(Method::GET, &poll_path, Zeroizing::new(Vec::new()))?;
            outcome =
                decode_mutation_outcome::<SelectedOrganizationView>(poll_status, &poll_bytes)?;
        }
        match outcome {
            RemoteMutation::Completed(view) => {
                Ok(OrgCreateOutcome::Created(selected_org_to_host(view)?))
            }
            RemoteMutation::Accepted => Ok(OrgCreateOutcome::Accepted { operation_id }),
        }
    }

    pub(crate) fn office_list(
        &self,
        org_id: Option<&str>,
    ) -> Result<ListOfficesResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/offices");
        let listed: WebOfficeList =
            self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))?;
        Ok(ListOfficesResult {
            offices: listed.offices.into_iter().map(office_view_to_info).collect(),
        })
    }

    pub(crate) fn office_restart(
        &self,
        org_id: Option<&str>,
        office_id: &str,
    ) -> Result<String, HostCliError> {
        let org = self.org_id(org_id)?;
        check_path_segment("office ID", office_id)?;
        let operation_id =
            org_host::ids::uuid_v7().map_err(|_| "no operation ID could be generated")?;
        let path = format!("/api/v1/organizations/{org}/offices/{office_id}/restart");
        let body = json!({ "operation_id": operation_id });
        let (status, bytes) = self.send_raw(Method::POST, &path, Self::encode(&body)?)?;
        let _ = decode_mutation_outcome::<Value>(status, &bytes)?;
        Ok(operation_id)
    }

    pub(crate) fn office_invite(
        &self,
        org_id: Option<&str>,
        params: &OfficeInvitationCreateParams,
    ) -> Result<OfficeInvitationCreateResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/offices/invitations");
        self.call_read(Method::POST, &path, Self::encode(params)?)
    }

    pub(crate) fn office_invitations(
        &self,
        org_id: Option<&str>,
    ) -> Result<OfficeInvitationListResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/offices/invitations");
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn office_approve(
        &self,
        org_id: Option<&str>,
        invitation_id: &str,
        check_code: &str,
    ) -> Result<OfficeInvitationApproveResult, HostCliError> {
        let org = self.org_id(org_id)?;
        check_path_segment("invitation ID", invitation_id)?;
        let path =
            format!("/api/v1/organizations/{org}/offices/invitations/{invitation_id}/approve");
        let body = json!({ "check_code": check_code });
        self.call_read(Method::POST, &path, Self::encode(&body)?)
    }

    pub(crate) fn office_decline(
        &self,
        org_id: Option<&str>,
        invitation_id: &str,
    ) -> Result<OfficeInvitationActionResult, HostCliError> {
        let org = self.org_id(org_id)?;
        check_path_segment("invitation ID", invitation_id)?;
        let path =
            format!("/api/v1/organizations/{org}/offices/invitations/{invitation_id}/decline");
        self.call_read(Method::POST, &path, Zeroizing::new(b"{}".to_vec()))
    }

    pub(crate) fn office_cancel(
        &self,
        org_id: Option<&str>,
        invitation_id: &str,
    ) -> Result<OfficeInvitationActionResult, HostCliError> {
        let org = self.org_id(org_id)?;
        check_path_segment("invitation ID", invitation_id)?;
        let path =
            format!("/api/v1/organizations/{org}/offices/invitations/{invitation_id}/cancel");
        self.call_read(Method::POST, &path, Zeroizing::new(b"{}".to_vec()))
    }

    pub(crate) fn office_remove(
        &self,
        org_id: Option<&str>,
        office_id: &str,
    ) -> Result<OfficeRemoveResult, HostCliError> {
        let org = self.org_id(org_id)?;
        check_path_segment("office ID", office_id)?;
        let path = format!("/api/v1/organizations/{org}/offices/{office_id}/remove");
        self.call_read(Method::POST, &path, Zeroizing::new(b"{}".to_vec()))
    }

    pub(crate) fn office_sync_status(
        &self,
        org_id: Option<&str>,
    ) -> Result<OfficeSyncStatusResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = format!("/api/v1/organizations/{org}/offices/sync-status");
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn project_list(
        &self,
        org_id: Option<&str>,
        include_archived: bool,
    ) -> Result<ProjectListResult, HostCliError> {
        let org = self.org_id(org_id)?;
        let path = if include_archived {
            format!("/api/v1/organizations/{org}/projects?include_archived=true")
        } else {
            format!("/api/v1/organizations/{org}/projects")
        };
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn project_inspect(
        &self,
        org_id: Option<&str>,
        project_ref: &str,
    ) -> Result<ProjectRecord, HostCliError> {
        let org = self.org_id(org_id)?;
        check_path_segment("project reference", project_ref)?;
        let path = format!("/api/v1/organizations/{org}/projects/{project_ref}");
        self.call_read(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    pub(crate) fn project_create(
        &self,
        input: &ProjectCreateInput<'_>,
    ) -> Result<ProjectRecord, HostCliError> {
        let org = self.org_id(input.org_id)?;
        let operation_id =
            org_host::ids::uuid_v7().map_err(|_| "no operation ID could be generated")?;
        let mut body = json!({
            "operation_id": operation_id,
            "name": input.name,
        });
        if let Some(slug) = input.slug {
            body["slug"] = json!(slug);
        }
        if let Some(owner_team_id) = input.owner_team_id {
            body["owner_team_id"] = json!(owner_team_id);
        }
        if let Some(parent_team_id) = input.parent_team_id {
            body["parent_team_id"] = json!(parent_team_id);
        }
        let path = format!("/api/v1/organizations/{org}/projects");
        let (status, bytes) = self.send_raw(Method::POST, &path, Self::encode(&body)?)?;
        let created = decode_mutation_outcome::<Value>(status, &bytes)?;
        let project_id = match created {
            RemoteMutation::Completed(val) => val
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| HostCliError::runtime("remote server answered no project ID"))?,
            RemoteMutation::Accepted => {
                return Err(HostCliError::runtime(
                    "project create is still in progress on the remote server",
                ));
            }
        };
        self.project_inspect(Some(org), &project_id)
    }
}

pub(crate) struct RemoteEnrollRpc<'a> {
    remote: &'a RemoteAdmin,
    org_id: String,
}

impl EnrollRpc for RemoteEnrollRpc<'_> {
    fn list_connections(
        &mut self,
        include_archived: bool,
    ) -> Result<Result<ProviderConnectionListResult, ApiError>, HostCliError> {
        let path = if include_archived {
            format!(
                "/api/v1/organizations/{}/provider-connections?include_archived=true",
                self.org_id
            )
        } else {
            format!("/api/v1/organizations/{}/provider-connections", self.org_id)
        };
        self.remote
            .call_office_api(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    fn enrollment_start(
        &mut self,
        params: &ProviderEnrollmentStartParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        check_path_segment("connection ID", &params.connection_id)?;
        let path = format!(
            "/api/v1/organizations/{}/provider-connections/{}/enroll/start",
            self.org_id, params.connection_id
        );
        let body = json!({
            "command_id": params.command_id,
            "provider": params.provider,
        });
        self.remote
            .call_office_api(Method::POST, &path, RemoteAdmin::encode(&body)?)
    }

    fn enrollment_status(
        &mut self,
        params: &ProviderEnrollmentStatusParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        check_path_segment("connection ID", &params.connection_id)?;
        check_path_segment("login ID", &params.login_id)?;
        let path = format!(
            "/api/v1/organizations/{}/provider-connections/{}/enroll/{}",
            self.org_id, params.connection_id, params.login_id
        );
        self.remote
            .call_office_api(Method::GET, &path, Zeroizing::new(Vec::new()))
    }

    fn enrollment_submit(
        &mut self,
        params: &ProviderEnrollmentSubmitParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        check_path_segment("connection ID", &params.connection_id)?;
        check_path_segment("login ID", &params.login_id)?;
        let path = format!(
            "/api/v1/organizations/{}/provider-connections/{}/enroll/{}/submit",
            self.org_id, params.connection_id, params.login_id
        );
        let body = json!({
            "command_id": params.command_id,
            "code": params.code,
        });
        self.remote
            .call_office_api(Method::POST, &path, RemoteAdmin::encode(&body)?)
    }

    fn enrollment_cancel(
        &mut self,
        params: &ProviderEnrollmentCancelParams,
    ) -> Result<Result<EnrollmentSessionView, ApiError>, HostCliError> {
        check_path_segment("connection ID", &params.connection_id)?;
        check_path_segment("login ID", &params.login_id)?;
        let path = format!(
            "/api/v1/organizations/{}/provider-connections/{}/enroll/{}/cancel",
            self.org_id, params.connection_id, params.login_id
        );
        let body = json!({ "command_id": params.command_id });
        self.remote
            .call_office_api(Method::POST, &path, RemoteAdmin::encode(&body)?)
    }

    fn credential_status(
        &mut self,
        params: &ProviderCredentialStatusParams,
    ) -> Result<Result<ProviderCredentialView, ApiError>, HostCliError> {
        check_path_segment("connection ID", &params.connection_id)?;
        let path = format!(
            "/api/v1/organizations/{}/provider-connections/{}/credential",
            self.org_id, params.connection_id
        );
        self.remote
            .call_office_api(Method::GET, &path, Zeroizing::new(Vec::new()))
    }
}

enum RemoteMutation<T> {
    Accepted,
    Completed(T),
}

fn check_path_segment(label: &str, segment: &str) -> Result<(), HostCliError> {
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment.contains(['/', '\\', '?', '#', '%'])
        || segment.bytes().any(|b| b.is_ascii_control())
    {
        return Err(HostCliError::usage(format!("invalid {label}: `{segment}`")));
    }
    Ok(())
}

fn session_expired_error() -> HostCliError {
    HostCliError::auth("remote CLI session has expired or been revoked")
        .with_code(ErrorCode::NotAuthorized)
        .with_help("Run `agentic-org sign-in --server` to sign in again.")
}

fn web_error_code_to_proto(code: WebErrorCode, status: StatusCode) -> ErrorCode {
    if status == StatusCode::UNAUTHORIZED {
        return ErrorCode::NotAuthorized;
    }
    serde_json::to_value(code)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or(if status == StatusCode::FORBIDDEN {
            ErrorCode::NotAuthorized
        } else {
            ErrorCode::Unavailable
        })
}

fn web_error_to_cli(error: WebError, status: StatusCode) -> HostCliError {
    if status == StatusCode::UNAUTHORIZED {
        return session_expired_error();
    }
    let code = web_error_code_to_proto(error.code, status);
    HostCliError::refused(code, error.message)
}

fn decode_read_response<T: DeserializeOwned>(
    status: StatusCode,
    bytes: &[u8],
) -> Result<T, HostCliError> {
    if status == StatusCode::UNAUTHORIZED {
        return Err(session_expired_error());
    }
    let decoded: ReadResponse<T> = serde_json::from_slice(bytes)
        .map_err(|_| HostCliError::runtime("invalid remote server response"))?;
    match decoded {
        ReadResponse::Result(data) if status.is_success() => Ok(data),
        ReadResponse::Error(err) => Err(web_error_to_cli(err, status)),
        _ => Err(HostCliError::runtime("unexpected remote server response")),
    }
}

fn decode_mutation_outcome<T: DeserializeOwned>(
    status: StatusCode,
    bytes: &[u8],
) -> Result<RemoteMutation<T>, HostCliError> {
    if status == StatusCode::UNAUTHORIZED {
        return Err(session_expired_error());
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| HostCliError::runtime("invalid remote server response"))?;
    if let Some(error) = value.get("error") {
        let parsed: WebError = serde_json::from_value(error.clone())
            .map_err(|_| HostCliError::runtime("invalid remote error response"))?;
        return Err(web_error_to_cli(parsed, status));
    }
    match value.get("outcome").and_then(Value::as_str) {
        Some("accepted") => Ok(RemoteMutation::Accepted),
        Some("completed") => {
            let result = value
                .get("result")
                .cloned()
                .ok_or_else(|| HostCliError::runtime("remote mutation missing result"))?;
            let parsed: T = serde_json::from_value(result)
                .map_err(|_| HostCliError::runtime("could not decode remote mutation result"))?;
            Ok(RemoteMutation::Completed(parsed))
        }
        Some("rejected") => {
            let err = value
                .get("error")
                .cloned()
                .ok_or_else(|| HostCliError::runtime("remote refusal missing error"))?;
            let parsed: WebError = serde_json::from_value(err)
                .map_err(|_| HostCliError::runtime("invalid remote refusal payload"))?;
            Err(web_error_to_cli(parsed, status))
        }
        _ => Err(HostCliError::runtime(
            "unexpected remote mutation outcome; check status and retry with the same operation",
        )),
    }
}

fn office_view_to_info(view: OfficeView) -> OfficeInfo {
    OfficeInfo {
        id: view.id,
        organization_id: view.organization_id,
        name: view.name,
        role: view.role,
        host: view.host,
        endpoint: None,
        status: view.status,
        status_reason: view.status_reason,
        next_restart_at: view.next_restart_at,
    }
}

fn selected_org_to_host(view: SelectedOrganizationView) -> Result<OrganizationView, HostCliError> {
    let recovery = match view.recovery {
        WebRecoveryState::Pending => HostRecoveryState::Pending,
        WebRecoveryState::Delivered => HostRecoveryState::Delivered,
        WebRecoveryState::Acknowledged => HostRecoveryState::Acknowledged,
        _ => {
            return Err(HostCliError::runtime(
                "remote server returned an unrecognized recovery state",
            ))
        }
    };
    Ok(OrganizationView {
        id: view.id,
        name: view.name,
        slug: view.slug,
        created_at: view.created_at,
        employee_id: view.employee_id,
        offices: view.offices.into_iter().map(office_view_to_info).collect(),
        recovery,
    })
}
