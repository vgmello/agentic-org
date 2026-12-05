//! Session RPC hooks: proxying a satellite employee's session RPCs to HQ after authorizing the caller.

use std::sync::Arc;

use zeroize::Zeroize;

use crate::federation_runtime::HqFederationSlot;
use crate::{federation_stream, serve};
use org_office::Office;
use org_proto::external_auth as ext;

pub(crate) struct SessionHooks {
    pub(crate) sessions: serve::SessionsFn,
    pub(crate) run_binding_verifier: Arc<dyn org_office_sessions::RunBindingVerifier>,
    pub(crate) record_agent_command: serve::RecordCommandFn,
    pub(crate) on_agent_stop: serve::AgentLifecycleHookFn,
}

fn proxied_session_target_employee(request: &org_proto::Request) -> Option<String> {
    use org_proto::sessions::{
        MemberSessionApprovalDecide, MemberSessionClearStall, MemberSessionGrants,
        MemberSessionInspect, MemberSessionInterrupt, MemberSessionList, MemberSessionStart,
        MemberSessionSteer, MemberSessionStop, MemberSessionTranscript,
    };
    if request.is::<MemberSessionStart>() {
        request
            .params::<MemberSessionStart>()
            .ok()
            .map(|p| p.employee_id)
    } else if request.is::<MemberSessionStop>() {
        request
            .params::<MemberSessionStop>()
            .ok()
            .map(|p| p.employee_id)
    } else if request.is::<MemberSessionInterrupt>() {
        // A person's live turn controls go to the office the agent runs on (`TASK-103`).
        request
            .params::<MemberSessionInterrupt>()
            .ok()
            .map(|p| p.employee_id)
    } else if request.is::<MemberSessionSteer>() {
        request
            .params::<MemberSessionSteer>()
            .ok()
            .map(|p| p.employee_id)
    } else if request.is::<MemberSessionApprovalDecide>() {
        request
            .params::<MemberSessionApprovalDecide>()
            .ok()
            .map(|p| p.employee_id)
    } else if request.is::<MemberSessionClearStall>() {
        request
            .params::<MemberSessionClearStall>()
            .ok()
            .map(|p| p.employee_id)
    } else if request.is::<MemberSessionInspect>() {
        request
            .params::<MemberSessionInspect>()
            .ok()
            .and_then(|p| p.employee_id)
    } else if request.is::<MemberSessionGrants>() {
        request
            .params::<MemberSessionGrants>()
            .ok()
            .and_then(|p| p.employee_id)
    } else if request.is::<MemberSessionList>() {
        request
            .params::<MemberSessionList>()
            .ok()
            .and_then(|p| p.employee_id)
    } else if request.is::<MemberSessionTranscript>() {
        request
            .params::<MemberSessionTranscript>()
            .ok()
            .and_then(|p| p.employee_id)
    } else {
        None
    }
}

fn authorize_hq_proxied_session_caller(
    office: &Office,
    caller_id: &str,
    method: &str,
) -> Result<bool, org_proto::ApiError> {
    let is_owner = caller_id == office.owner_member_id();
    let is_active_person = is_owner
        || office
            .load_employee(caller_id)
            .ok()
            .flatten()
            .is_some_and(|e| {
                e.kind == org_office::organization_family::records::EmployeeKind::Person
                    && e.status == org_office::organization_family::records::EmployeeStatus::Active
            });
    match method {
        "member.session_approval" | "member.session_clear_stall" | "member.session_transcript" => {
            if is_owner {
                Ok(true)
            } else {
                Err(org_proto::ApiError::new(
                    org_proto::ErrorCode::NotAuthorized,
                    "only the organization owner may perform this session operation",
                ))
            }
        }
        m if federation_stream::is_proxied_provider_enrollment_method(m) => {
            if is_owner {
                Ok(true)
            } else {
                Err(org_proto::ApiError::new(
                    org_proto::ErrorCode::NotAuthorized,
                    "only the organization owner may manage provider credentials",
                ))
            }
        }
        _ => {
            if is_active_person {
                Ok(is_owner)
            } else {
                Err(org_proto::ApiError::new(
                    org_proto::ErrorCode::NotAuthorized,
                    "only an active person or the owner may inspect or manage remote agent sessions",
                ))
            }
        }
    }
}

fn rewrite_proxied_employee_id(
    request: &org_proto::Request,
    resolved_target_id: &str,
) -> org_proto::Request {
    let mut forwarded = request.clone();
    if let Some(obj) = forwarded.params.as_object_mut() {
        obj.insert(
            "employee_id".to_owned(),
            serde_json::Value::String(resolved_target_id.to_owned()),
        );
    }
    forwarded
}

fn is_safe_office_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

struct ParsedEnrollmentTarget {
    office_id: Option<String>,
    /// Populated only for `provider.enrollment_start` when `provider` was omitted by the caller,
    /// so HQ can resolve the authoritative `provider_type` before forwarding to a satellite.
    start_connection_without_provider: Option<String>,
}

fn parse_enrollment_target(
    request: &org_proto::Request,
) -> Result<ParsedEnrollmentTarget, org_proto::ApiError> {
    use org_proto::sessions::{
        ProviderCredentialRevoke, ProviderCredentialStatus, ProviderEnrollmentCancel,
        ProviderEnrollmentStart, ProviderEnrollmentStatus, ProviderEnrollmentSubmit,
    };
    let invalid = || {
        org_proto::ApiError::new(
            org_proto::ErrorCode::InvalidRequest,
            format!("invalid params for `{}`", request.method),
        )
    };
    if request.is::<ProviderEnrollmentStart>() {
        let p = request
            .params::<ProviderEnrollmentStart>()
            .map_err(|_| invalid())?;
        return Ok(ParsedEnrollmentTarget {
            office_id: p.office_id,
            start_connection_without_provider: p.provider.is_none().then_some(p.connection_id),
        });
    }
    if request.is::<ProviderEnrollmentStatus>() {
        let p = request
            .params::<ProviderEnrollmentStatus>()
            .map_err(|_| invalid())?;
        return Ok(ParsedEnrollmentTarget {
            office_id: p.office_id,
            start_connection_without_provider: None,
        });
    }
    if request.is::<ProviderEnrollmentSubmit>() {
        let mut p = request
            .params::<ProviderEnrollmentSubmit>()
            .map_err(|_| invalid())?;
        // Never retain submitted callback codes or tokens in temporary HQ memory.
        p.code.zeroize();
        return Ok(ParsedEnrollmentTarget {
            office_id: p.office_id,
            start_connection_without_provider: None,
        });
    }
    if request.is::<ProviderEnrollmentCancel>() {
        let p = request
            .params::<ProviderEnrollmentCancel>()
            .map_err(|_| invalid())?;
        return Ok(ParsedEnrollmentTarget {
            office_id: p.office_id,
            start_connection_without_provider: None,
        });
    }
    if request.is::<ProviderCredentialStatus>() {
        let p = request
            .params::<ProviderCredentialStatus>()
            .map_err(|_| invalid())?;
        return Ok(ParsedEnrollmentTarget {
            office_id: p.office_id,
            start_connection_without_provider: None,
        });
    }
    if request.is::<ProviderCredentialRevoke>() {
        let p = request
            .params::<ProviderCredentialRevoke>()
            .map_err(|_| invalid())?;
        return Ok(ParsedEnrollmentTarget {
            office_id: p.office_id,
            start_connection_without_provider: None,
        });
    }
    Err(invalid())
}

fn is_local_org_owner(office: &Office, caller_id: &str) -> bool {
    let effective_owner = office.effective_owner_member_id();
    (caller_id == effective_owner && caller_id != office.info().office_id)
        || (matches!(office.is_hq(), Ok(true)) && caller_id == office.owner_member_id())
}

fn try_proxy_remote_enrollment_rpc(
    office: &Office,
    hq_fed_slot: &HqFederationSlot,
    member: Option<&str>,
    request: &org_proto::Request,
) -> Option<org_proto::Response> {
    if !federation_stream::is_proxied_provider_enrollment_method(&request.method) {
        return None;
    }
    let Some(caller_id) = member else {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(org_proto::ErrorCode::NotBound, "connection is not bound"),
        ));
    };
    if !is_local_org_owner(office, caller_id) {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(
                org_proto::ErrorCode::NotAuthorized,
                "only the organization owner may manage provider credentials",
            ),
        ));
    }
    let parsed = match parse_enrollment_target(request) {
        Ok(p) => p,
        Err(err) => return Some(org_proto::Response::error(request.id, err)),
    };
    let target_office = parsed.office_id?;
    if !is_safe_office_id(&target_office) {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(
                org_proto::ErrorCode::InvalidRequest,
                "invalid target office_id",
            ),
        ));
    }
    if target_office == office.info().office_id {
        return None;
    }
    if !matches!(office.is_hq(), Ok(true)) {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(
                org_proto::ErrorCode::NotFound,
                format!("office `{target_office}` is not served by this office"),
            ),
        ));
    }
    let known = match office.list_org_offices() {
        Ok(offices) => offices.iter().any(|o| o.id.as_str() == target_office),
        Err(_) => {
            return Some(org_proto::Response::error(
                request.id,
                org_proto::ApiError::new(
                    org_proto::ErrorCode::StorageError,
                    "could not verify target satellite office",
                ),
            ));
        }
    };
    if !known {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(
                org_proto::ErrorCode::NotFound,
                format!("unknown satellite office `{target_office}`"),
            ),
        ));
    }
    match org_office::is_peer_revoked(office, &target_office, None) {
        Ok(true) => {
            return Some(org_proto::Response::error(
                request.id,
                org_proto::ApiError::new(
                    org_proto::ErrorCode::NotFound,
                    format!("satellite office `{target_office}` has been removed"),
                ),
            ));
        }
        Ok(false) => {}
        Err(_) => {
            return Some(org_proto::Response::error(
                request.id,
                org_proto::ApiError::new(
                    org_proto::ErrorCode::Unavailable,
                    "could not verify satellite office status",
                ),
            ));
        }
    }
    let Some(hq_fed) = hq_fed_slot.get() else {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(
                org_proto::ErrorCode::Unavailable,
                format!(
                    "satellite office `{target_office}` is not reachable (HQ federation listener disabled)"
                ),
            ),
        ));
    };
    let resolved_request = if let Some(conn_id) = parsed.start_connection_without_provider {
        match office.load_provider_connection(&conn_id) {
            Ok(Some(conn)) => {
                let mut forwarded = request.clone();
                if let Some(obj) = forwarded.params.as_object_mut() {
                    obj.insert(
                        "provider".to_owned(),
                        serde_json::Value::String(conn.provider_type),
                    );
                }
                Some(forwarded)
            }
            Ok(None) => {
                return Some(org_proto::Response::error(
                    request.id,
                    org_proto::ApiError::new(
                        org_proto::ErrorCode::NotFound,
                        "provider connection not found",
                    ),
                ));
            }
            Err(_) => {
                return Some(org_proto::Response::error(
                    request.id,
                    org_proto::ApiError::new(
                        org_proto::ErrorCode::StorageError,
                        "could not read connection",
                    ),
                ));
            }
        }
    } else {
        None
    };
    let forwarded = resolved_request.as_ref().unwrap_or(request);
    // Keep the proxy deadline strictly below `agentic-org-web`'s 5 s `OFFICE_DEADLINE` so a
    // stalled satellite never times out and evicts the Web BFF's shared multiplexed channel.
    match hq_fed.proxy_session_rpc(
        &target_office,
        caller_id,
        true,
        forwarded,
        std::time::Duration::from_secs(4),
    ) {
        Ok(resp) => Some(resp),
        Err(err) => Some(org_proto::Response::error(request.id, err)),
    }
}

fn try_proxy_remote_session_rpc(
    office: &Office,
    hq_fed_slot: &HqFederationSlot,
    member: Option<&str>,
    request: &org_proto::Request,
) -> Option<org_proto::Response> {
    if let Some(resp) = try_proxy_remote_enrollment_rpc(office, hq_fed_slot, member, request) {
        return Some(resp);
    }
    if !matches!(office.is_hq(), Ok(true))
        || !federation_stream::is_proxied_session_method(&request.method)
    {
        return None;
    }
    let target_raw = proxied_session_target_employee(request)?;
    let target_id = office
        .org_snapshot()
        .ok()
        .and_then(|snap| {
            snap.members
                .into_iter()
                .find(|m| m.id == target_raw || m.handle.as_deref() == Some(target_raw.as_str()))
                .map(|m| m.id)
        })
        .unwrap_or(target_raw);
    let target_office = org_office::resolve_employee_office(office, &target_id).ok()?;
    if target_office == office.info().office_id {
        return None;
    }
    let Some(caller_id) = member else {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(org_proto::ErrorCode::NotBound, "connection is not bound"),
        ));
    };
    let caller_is_owner =
        match authorize_hq_proxied_session_caller(office, caller_id, &request.method) {
            Ok(is_owner) => is_owner,
            Err(err) => return Some(org_proto::Response::error(request.id, err)),
        };
    let Some(hq_fed) = hq_fed_slot.get() else {
        return Some(org_proto::Response::error(
            request.id,
            org_proto::ApiError::new(
                org_proto::ErrorCode::Unavailable,
                format!("satellite office `{target_office}` is not reachable (HQ federation listener disabled)"),
            ),
        ));
    };
    let forwarded = rewrite_proxied_employee_id(request, &target_id);
    // Keep the proxy deadline strictly below `agentic-org-web`'s 5 s `OFFICE_DEADLINE` so a
    // stalled satellite never times out and evicts the Web BFF's shared multiplexed channel.
    match hq_fed.proxy_session_rpc(
        &target_office,
        caller_id,
        caller_is_owner,
        &forwarded,
        std::time::Duration::from_secs(4),
    ) {
        Ok(resp) => Some(resp),
        Err(err) => Some(org_proto::Response::error(request.id, err)),
    }
}

pub(crate) fn build_session_hooks(
    office: &Arc<Office>,
    session_manager: &Arc<org_office_sessions::SessionManager>,
    hq_fed_slot: &HqFederationSlot,
    live: &Arc<crate::live::LiveEvents>,
) -> SessionHooks {
    SessionHooks {
        sessions: {
            let office = Arc::clone(office);
            let sessions = Arc::clone(session_manager);
            let hq_fed = Arc::clone(hq_fed_slot);
            Box::new(move |member, request| {
                if let Some(proxied) =
                    try_proxy_remote_session_rpc(&office, &hq_fed, member, request)
                {
                    return Some(proxied);
                }
                sessions.dispatch_rpc(member, request)
            })
        },
        run_binding_verifier: Arc::new(org_office_sessions::LocalPeerPidVerifier::new(
            session_manager.bindings().clone(),
        )),
        record_agent_command: {
            let sessions = Arc::clone(session_manager);
            Box::new(move |member_id, method| sessions.record_accepted_command(member_id, method))
        },
        on_agent_stop: {
            let sessions = Arc::clone(session_manager);
            let auth = ExternalAuth(Arc::clone(&sessions), Arc::clone(office), Arc::clone(live));
            Box::new(move |employee_id, reason| {
                // Pausing or offboarding ends both leases: the managed run and any external one.
                sessions.revoke_external_lease(employee_id, reason);
                let _ = sessions.stop_session(employee_id, reason);
                auth.publish_presence(employee_id);
            })
        },
    }
}

/// External (BYOA) agent auth over the office's session manager (`TASK-137`).
pub(crate) struct ExternalAuth(
    pub(crate) Arc<org_office_sessions::SessionManager>,
    pub(crate) Arc<Office>,
    pub(crate) Arc<crate::live::LiveEvents>,
);

impl ExternalAuth {
    fn publish_presence(&self, member: &str) {
        let overlay = crate::wake_bridge::SessionRuntimeOverlay::new(Arc::clone(&self.0));
        let params = org_proto::directory::WhoParams {
            member: Some(member.to_owned()),
            ..Default::default()
        };
        let Ok(Ok(result)) = self.1.who_with_runtime(&params, &overlay) else {
            return;
        };
        let Some(card) = result.members.into_iter().next() else {
            return;
        };
        let (mode, external) = crate::wake_bridge::session_summary(
            &self.1,
            &self.0,
            member,
            card.kind,
            card.office.as_ref().map(|o| o.id.as_str()),
        );
        self.2
            .publish_presence(org_proto::directory::MemberPresenceChangedData {
                member_id: card.id,
                session_mode: mode,
                external_session: external,
                presence: card.presence,
                last_seen_at: org_office::format_rfc3339_ms(crate::wake_bridge::now_ms()),
                status: card.status,
                status_expires_at: card.status_expires_at,
                current_task_id: card.current_task_id,
            });
    }
}

impl serve::ExternalAuthPort for ExternalAuth {
    fn login_request(
        &self,
        member_id: &str,
        params: &ext::AuthLoginRequestParams,
    ) -> Result<ext::AuthLoginRequestResult, org_proto::ApiError> {
        self.0.external_login_request(member_id, params)
    }

    fn login_poll(
        &self,
        request_id: &str,
    ) -> Result<ext::AuthLoginPollResult, org_proto::ApiError> {
        self.0.external_login_poll(request_id)
    }

    fn challenge(
        &self,
        member_id: &str,
        session_id: &str,
        purpose: ext::ChallengePurpose,
    ) -> Result<ext::AuthChallengeResult, org_proto::ApiError> {
        self.0.external_challenge(member_id, session_id, purpose)
    }

    fn exchange(
        &self,
        member_id: &str,
        params: &ext::SignedChallengeParams,
    ) -> Result<ext::AuthExchangeResult, org_proto::ApiError> {
        self.0.external_exchange(member_id, params)
    }

    fn logout(
        &self,
        member_id: &str,
        params: &ext::SignedChallengeParams,
    ) -> Result<ext::AuthLogoutResult, org_proto::ApiError> {
        let result = self.0.external_logout(member_id, params)?;
        if result.revoked {
            self.publish_presence(member_id);
        }
        Ok(result)
    }

    fn whoami(&self, member_id: &str, external_session: Option<&str>) -> ext::AuthWhoamiResult {
        self.0.external_whoami(member_id, external_session)
    }

    fn approve(
        &self,
        actor: &str,
        params: &ext::MemberExternalApproveParams,
    ) -> Result<ext::ExternalSessionView, org_proto::ApiError> {
        let result = self.0.external_approve(actor, params)?;
        self.publish_presence(&result.employee_id);
        Ok(result)
    }

    fn bind(
        &self,
        actor: &str,
        employee_id: &str,
        params: &ext::MemberExternalBindParams,
    ) -> Result<ext::ExternalSessionView, org_proto::ApiError> {
        let result = self.0.external_bind(actor, employee_id, params)?;
        self.publish_presence(employee_id);
        Ok(result)
    }

    fn sessions(
        &self,
        actor: &str,
        employee_id: &str,
        limit: Option<u32>,
    ) -> Result<ext::MemberExternalSessionsResult, org_proto::ApiError> {
        self.0.external_sessions(actor, employee_id, limit)
    }

    fn pending(
        &self,
        actor: &str,
        employee_id: Option<&str>,
    ) -> Result<ext::MemberExternalPendingResult, org_proto::ApiError> {
        self.0.external_pending(actor, employee_id)
    }

    fn renew(
        &self,
        actor: &str,
        employee_id: &str,
        params: &ext::MemberExternalRenewParams,
    ) -> Result<ext::ExternalSessionView, org_proto::ApiError> {
        let result = self.0.external_renew(actor, employee_id, params)?;
        self.publish_presence(employee_id);
        Ok(result)
    }

    fn revoke(
        &self,
        actor: &str,
        employee_id: &str,
        session_id: Option<&str>,
    ) -> Result<ext::MemberExternalRevokeResult, org_proto::ApiError> {
        let result = self.0.external_revoke(actor, employee_id, session_id)?;
        if result.revoked {
            self.publish_presence(employee_id);
        }
        Ok(result)
    }

    fn verify(&self, member_id: &str, token: Option<&str>) -> Option<String> {
        self.0.verify_external_token(member_id, token)
    }

    fn is_active(&self, member_id: &str, session_id: &str) -> bool {
        self.0.external_binding_active(member_id, session_id)
    }
}
