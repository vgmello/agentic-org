//! End-to-end HQ <-> satellite provider credential enrollment, status, cancel, and revoke tests
//! (`TASK-333.62` / `ENROLL-2`):
//!
//! Proves that the organization owner can enroll, inspect, cancel, and revoke provider credentials
//! on a joined satellite office directly from HQ over mTLS federation, that the sealed credential
//! lands ONLY inside the satellite vault (absent from HQ's vault and disk), and that non-owners,
//! mismatched `login_id`s, unknown/removed offices, invalid `office_id`s, and offline satellites
//! fail closed.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use org_office::{Office, TestOffice};
use org_proto::org::MemberAddPersonParams;
use org_proto::sessions::{
    EnrollmentSessionView, EnrollmentState, ProviderCredentialRevoke,
    ProviderCredentialRevokeParams, ProviderCredentialStatus, ProviderCredentialStatusParams,
    ProviderCredentialView, ProviderEnrollmentCancel, ProviderEnrollmentCancelParams,
    ProviderEnrollmentStart, ProviderEnrollmentStartParams, ProviderEnrollmentStatus,
    ProviderEnrollmentStatusParams, ProviderEnrollmentSubmit, ProviderEnrollmentSubmitParams,
};
use org_proto::{ErrorCode, Outcome, Request};

use super::a2a_messaging::{
    enroll_satellite, hire_agent_at, setup_provider_on_hq, wait_until, LiveOfficeNode,
};

fn add_person(hq: &Office, owner: &str, team_id: &str, name: &str, handle: &str) -> String {
    let params: MemberAddPersonParams = serde_json::from_value(serde_json::json!({
        "command_id": hq.mint_id().to_string(),
        "display_name": name,
        "handle": handle,
        "home_team_id": team_id,
    }))
    .unwrap();
    hq.submit_org(
        owner,
        org_office::rules::OrgCommand::MemberAddPerson(params),
    )
    .unwrap()
    .unwrap()
    .id
    .unwrap()
}

fn dir_contains_bytes(root: &Path, needle: &[u8]) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if dir_contains_bytes(&path, needle) {
                return true;
            }
        } else if let Ok(bytes) = std::fs::read(&path) {
            if bytes.windows(needle.len()).any(|w| w == needle) {
                return true;
            }
        }
    }
    false
}

#[test]
fn hq_owner_enrolls_inspects_cancels_and_revokes_satellite_credentials_without_persisting_on_hq() {
    let hq = Arc::new(Office::for_test_with_real_ca(TestOffice::sqlite(
        org_office_sqlite::sqlite_backend(),
    )));
    let owner = hq.owner_member_id().to_owned();
    let hq_id = hq.info().office_id.clone();
    let team_id = hq.org_snapshot().unwrap().teams[0].id.clone();
    let (conn_id, profile_id) = setup_provider_on_hq(&hq, &owner);
    let agent_id = hire_agent_at(&hq, &owner, &team_id, &hq_id, &profile_id, "Ada", "ada");
    let person_id = add_person(&hq, &owner, &team_id, "Non Owner", "non-owner");

    let hq_node = LiveOfficeNode::start(Arc::clone(&hq), true, false);
    let hq_addr = hq_node.hq_fed_addr();
    let (_sat_dir, sat) = enroll_satellite(&hq, &owner, &hq_addr, "SatEnroll", 71);
    let sat_id = sat.info().office_id.clone();
    let sat_node = LiveOfficeNode::start(Arc::clone(&sat), false, true);

    // Wait until the satellite persistent mTLS stream has synced HQ's owner & provider connection.
    wait_until(
        Duration::from_secs(10),
        "satellite syncs provider connection and HQ owner",
        || {
            sat_node.notify_sat_sync();
            sat.effective_owner_member_id() == owner
                && sat
                    .load_provider_connection(&conn_id)
                    .is_ok_and(|c| c.is_some())
        },
    );

    // 1. Non-owner agent and non-owner person fail closed on satellite-targeted enrollment RPCs.
    for non_owner in [&agent_id, &person_id] {
        let via_grant = non_owner == &person_id;
        let start_unauth = Request::new::<ProviderEnrollmentStart>(
            10,
            &ProviderEnrollmentStartParams {
                command_id: hq.mint_id().to_string(),
                connection_id: conn_id.clone(),
                provider: None,
                office_id: Some(sat_id.clone()),
            },
        )
        .unwrap();
        assert!(matches!(
            hq_node
                .shared
                .answer_for_test(&start_unauth, non_owner, via_grant)
                .outcome,
            Outcome::Error(ref e) if e.code == ErrorCode::NotAuthorized
        ));

        let status_unauth = Request::new::<ProviderCredentialStatus>(
            11,
            &ProviderCredentialStatusParams {
                connection_id: conn_id.clone(),
                office_id: Some(sat_id.clone()),
            },
        )
        .unwrap();
        assert!(matches!(
            hq_node
                .shared
                .answer_for_test(&status_unauth, non_owner, via_grant)
                .outcome,
            Outcome::Error(ref e) if e.code == ErrorCode::NotAuthorized
        ));
    }

    // 2. Unknown and malformed office IDs fail closed on HQ.
    let unknown_office = Request::new::<ProviderCredentialStatus>(
        12,
        &ProviderCredentialStatusParams {
            connection_id: conn_id.clone(),
            office_id: Some(hq.mint_id().to_string()),
        },
    )
    .unwrap();
    assert!(matches!(
        hq_node
            .shared
            .answer_for_test(&unknown_office, &owner, true)
            .outcome,
        Outcome::Error(ref e) if e.code == ErrorCode::NotFound
    ));

    let bad_office = Request::new::<ProviderCredentialStatus>(
        13,
        &ProviderCredentialStatusParams {
            connection_id: conn_id.clone(),
            office_id: Some("../bad-office".into()),
        },
    )
    .unwrap();
    assert!(matches!(
        hq_node
            .shared
            .answer_for_test(&bad_office, &owner, true)
            .outcome,
        Outcome::Error(ref e) if e.code == ErrorCode::InvalidRequest
    ));

    // 3. Direct call on satellite targeting HQ's office_id fails closed with NotFound.
    let wrong_target_on_sat = Request::new::<ProviderCredentialStatus>(
        14,
        &ProviderCredentialStatusParams {
            connection_id: conn_id.clone(),
            office_id: Some(hq_id.clone()),
        },
    )
    .unwrap();
    assert!(matches!(
        sat_node
            .shared
            .answer_for_test(&wrong_target_on_sat, &owner, true)
            .outcome,
        Outcome::Error(ref e) if e.code == ErrorCode::NotFound
    ));

    // 4. Start + cancel roundtrip targeting the satellite office from HQ.
    let cancel_start_req = Request::new::<ProviderEnrollmentStart>(
        20,
        &ProviderEnrollmentStartParams {
            command_id: hq.mint_id().to_string(),
            connection_id: conn_id.clone(),
            provider: None,
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(cancel_start_val) = hq_node
        .shared
        .answer_for_test(&cancel_start_req, &owner, true)
        .outcome
    else {
        panic!("proxied enrollment_start for cancel test failed");
    };
    let cancel_started: EnrollmentSessionView = serde_json::from_value(cancel_start_val).unwrap();
    assert_eq!(cancel_started.state, EnrollmentState::AwaitingCode);

    // Poll status over HQ -> satellite mTLS.
    let poll_req = Request::new::<ProviderEnrollmentStatus>(
        21,
        &ProviderEnrollmentStatusParams {
            connection_id: conn_id.clone(),
            login_id: cancel_started.login_id.clone(),
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(poll_val) = hq_node
        .shared
        .answer_for_test(&poll_req, &owner, true)
        .outcome
    else {
        panic!("proxied enrollment_status failed");
    };
    let polled: EnrollmentSessionView = serde_json::from_value(poll_val).unwrap();
    assert_eq!(polled.login_id, cancel_started.login_id);
    assert_eq!(polled.state, EnrollmentState::AwaitingCode);

    // Mismatched login_id fails closed with NotFound.
    let wrong_login_req = Request::new::<ProviderEnrollmentStatus>(
        22,
        &ProviderEnrollmentStatusParams {
            connection_id: conn_id.clone(),
            login_id: "enroll-does-not-exist".into(),
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    assert!(matches!(
        hq_node
            .shared
            .answer_for_test(&wrong_login_req, &owner, true)
            .outcome,
        Outcome::Error(ref e) if e.code == ErrorCode::NotFound
    ));

    // Cancel succeeds on satellite.
    let cancel_req = Request::new::<ProviderEnrollmentCancel>(
        23,
        &ProviderEnrollmentCancelParams {
            command_id: hq.mint_id().to_string(),
            connection_id: conn_id.clone(),
            login_id: cancel_started.login_id,
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(cancel_val) = hq_node
        .shared
        .answer_for_test(&cancel_req, &owner, true)
        .outcome
    else {
        panic!("proxied enrollment_cancel failed");
    };
    let cancelled: EnrollmentSessionView = serde_json::from_value(cancel_val).unwrap();
    assert_eq!(cancelled.state, EnrollmentState::Cancelled);

    // 5. Full lifecycle: enrollment_start -> enrollment_submit -> credential_status -> credential_revoke.
    let secret = "sk-ant-oat-satellite-only-secret-token-774411";
    let start_req = Request::new::<ProviderEnrollmentStart>(
        30,
        &ProviderEnrollmentStartParams {
            command_id: hq.mint_id().to_string(),
            connection_id: conn_id.clone(),
            provider: None,
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(start_val) = hq_node
        .shared
        .answer_for_test(&start_req, &owner, true)
        .outcome
    else {
        panic!("proxied enrollment_start failed");
    };
    let started: EnrollmentSessionView = serde_json::from_value(start_val).unwrap();
    assert_eq!(started.state, EnrollmentState::AwaitingCode);

    let submit_req = Request::new::<ProviderEnrollmentSubmit>(
        31,
        &ProviderEnrollmentSubmitParams {
            command_id: hq.mint_id().to_string(),
            connection_id: conn_id.clone(),
            login_id: started.login_id,
            code: secret.to_owned(),
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(submit_val) = hq_node
        .shared
        .answer_for_test(&submit_req, &owner, true)
        .outcome
    else {
        panic!("proxied enrollment_submit failed");
    };
    let submitted: EnrollmentSessionView = serde_json::from_value(submit_val).unwrap();
    assert_eq!(submitted.state, EnrollmentState::Completed);

    // Satellite credential_status queried via HQ reports enrolled=true with satellite's office_id.
    let sat_status_req = Request::new::<ProviderCredentialStatus>(
        32,
        &ProviderCredentialStatusParams {
            connection_id: conn_id.clone(),
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(sat_status_val) = hq_node
        .shared
        .answer_for_test(&sat_status_req, &owner, true)
        .outcome
    else {
        panic!("proxied credential_status failed");
    };
    let sat_status: ProviderCredentialView = serde_json::from_value(sat_status_val).unwrap();
    assert_eq!(sat_status.office_id, sat_id);
    assert!(sat_status.enrolled);

    // Secret is sealed strictly inside the satellite vault and completely absent from HQ.
    let sat_unwrapped = sat_node
        .sessions
        .enrollment()
        .vault()
        .load_unwrapped(&conn_id)
        .unwrap()
        .expect("satellite vault must contain enrolled credential");
    assert_eq!(sat_unwrapped.as_slice(), secret.as_bytes());
    assert!(
        hq_node
            .sessions
            .enrollment()
            .vault()
            .load_unwrapped(&conn_id)
            .unwrap()
            .is_none(),
        "HQ vault must NOT contain satellite credential"
    );
    assert!(
        !dir_contains_bytes(hq.durable_root(), secret.as_bytes()),
        "raw secret must never be persisted anywhere under HQ durable_root"
    );
    assert!(
        !dir_contains_bytes(sat.durable_root(), secret.as_bytes()),
        "raw secret must be sealed, never plaintext on satellite disk"
    );

    // HQ local status (office_id omitted AND office_id == hq_id) stays unenrolled.
    for local_target in [None, Some(hq_id.clone())] {
        let hq_status_req = Request::new::<ProviderCredentialStatus>(
            33,
            &ProviderCredentialStatusParams {
                connection_id: conn_id.clone(),
                office_id: local_target,
            },
        )
        .unwrap();
        let Outcome::Result(hq_status_val) = hq_node
            .shared
            .answer_for_test(&hq_status_req, &owner, true)
            .outcome
        else {
            panic!("HQ local credential_status failed");
        };
        let hq_status: ProviderCredentialView = serde_json::from_value(hq_status_val).unwrap();
        assert_eq!(hq_status.office_id, hq_id);
        assert!(!hq_status.enrolled);
    }

    // Revoke satellite credential from HQ.
    let revoke_req = Request::new::<ProviderCredentialRevoke>(
        34,
        &ProviderCredentialRevokeParams {
            command_id: hq.mint_id().to_string(),
            connection_id: conn_id.clone(),
            office_id: Some(sat_id.clone()),
        },
    )
    .unwrap();
    let Outcome::Result(revoke_val) = hq_node
        .shared
        .answer_for_test(&revoke_req, &owner, true)
        .outcome
    else {
        panic!("proxied credential_revoke failed");
    };
    let revoked: ProviderCredentialView = serde_json::from_value(revoke_val).unwrap();
    assert_eq!(revoked.office_id, sat_id);
    assert!(!revoked.enrolled);
    assert!(sat_node
        .sessions
        .enrollment()
        .vault()
        .load_unwrapped(&conn_id)
        .unwrap()
        .is_none());

    // 6. Offline/disconnected satellite fails closed with Unavailable.
    drop(sat_node);
    wait_until(
        Duration::from_secs(5),
        "HQ observes satellite disconnect",
        || {
            matches!(
                hq_node
                    .shared
                    .answer_for_test(&sat_status_req, &owner, true)
                    .outcome,
                Outcome::Error(ref e) if e.code == ErrorCode::Unavailable
            )
        },
    );

    // 7. Removed satellite fails closed with NotFound.
    hq.remove_satellite_office(&owner, &sat_id)
        .unwrap()
        .unwrap();
    assert!(matches!(
        hq_node
            .shared
            .answer_for_test(&sat_status_req, &owner, true)
            .outcome,
        Outcome::Error(ref e) if e.code == ErrorCode::NotFound
    ));
}
