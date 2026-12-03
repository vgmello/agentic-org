use serde_json::{json, Value};

use crate::journal::{fingerprint_input, Journaled};
use crate::listen::*;
use crate::ops::*;
use crate::web::*;
use crate::*;

const MAC: &str = "8637d563af0edf21100827a4a0a1f79f0053b6d974f0a9afb30465412e4b95a5";

#[test]
fn the_contract_has_its_own_version_space() {
    assert_eq!(API_VERSION, 1);
    assert_eq!(SUPPORTED_API, ApiRange { min: 1, max: 1 });
    assert_eq!(Hello::METHOD, "hello");
    // `hello` answers with the instance.
    let hello = HelloResult::host("0.0.0", "This computer")
        .with_instance_id("0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a1");
    assert_eq!(
        serde_json::to_value(&hello).unwrap()["instance_id"],
        "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a1"
    );
}

#[test]
fn op_methods() {
    for (method, want) in [
        (AccountVerify::METHOD, "account.verify"),
        (SessionRenew::METHOD, "session.renew"),
        (SessionEnd::METHOD, "session.end"),
        (SessionGrant::METHOD, "session.grant"),
        (OfficeList::METHOD, "office.list"),
        (OfficeRestart::METHOD, "office.restart"),
        (OfficeOpenChannel::METHOD, "office.open_channel"),
        (OperationGet::METHOD, "operation.get"),
        (TlsFetch::METHOD, "tls.fetch"),
        (WebServing::METHOD, "web.serving"),
        (TlsSet::METHOD, "tls.set"),
        (RecoveryRelease::METHOD, "recovery.release"),
        (RecoveryAcknowledge::METHOD, "recovery.acknowledge"),
        (Subscribe::METHOD, "subscribe"),
        (crate::browser::LinkRegister::METHOD, "link.register"),
        (crate::browser_accounts::LinkInspect::METHOD, "link.inspect"),
        (
            crate::browser_accounts::LinkRegisterAttach::METHOD,
            "link.register_attach",
        ),
        (
            crate::browser_accounts::LinkSetPassword::METHOD,
            "link.set_password",
        ),
        (
            crate::browser_accounts::BrowserChangePassword::METHOD,
            "browser.change_password",
        ),
        (
            crate::browser_accounts::BrowserAccountPreferencesSet::METHOD,
            "browser.account.preferences.set",
        ),
        (
            crate::browser_accounts::BrowserOrgAccessList::METHOD,
            "browser.org_access_list",
        ),
        (
            crate::browser_accounts::BrowserOrgInvite::METHOD,
            "browser.org_invite",
        ),
        (
            crate::browser_accounts::BrowserOrgPasswordResetLink::METHOD,
            "browser.org_password_reset_link",
        ),
        (
            crate::browser_accounts::BrowserOrgRemoveAccess::METHOD,
            "browser.org_remove_access",
        ),
        (
            crate::browser_accounts::BrowserOrgOwnerHandover::METHOD,
            "browser.org_owner_handover",
        ),
        (
            crate::browser_accounts::BrowserAdminHandover::METHOD,
            "browser.admin_handover",
        ),
        (crate::browser::SessionSignIn::METHOD, "session.sign_in"),
        (crate::browser::SessionValidate::METHOD, "session.validate"),
        (crate::browser::BrowserSessionEnd::METHOD, "session.end"),
        (
            crate::browser::BrowserCliApprovalDecide::METHOD,
            "browser.cli_approval_decide",
        ),
        (CliApprovalCreate::METHOD, "cli.approval.create"),
        (CliApprovalPoll::METHOD, "cli.approval.poll"),
    ] {
        assert_eq!(method, want);
    }
    for (name, want) in [
        (event::ORGANIZATION_CREATED, "organization.created"),
        (event::ORGANIZATION_CHANGED, "organization.changed"),
        (event::OFFICE_STATUS_CHANGED, "office.status_changed"),
        (event::ACCOUNT_CHANGED, "account.changed"),
        (event::TLS_RENEW, "tls.renew"),
        (crate::browser::SESSION_ENDED, "session.ended"),
    ] {
        assert_eq!(name, want);
    }
}

#[test]
fn sign_in_has_its_wire_shape_and_hides_its_secrets() {
    let params: AccountVerifyParams =
        serde_json::from_value(json!({"login": "ada", "password": "correct horse"})).unwrap();
    assert_eq!(params.password.expose(), "correct horse");
    assert!(!format!("{params:?}").contains("correct horse"));

    let wire = json!({
        "session": "an-opaque-handle",
        "account": "01M72N8MG00000000000000A01",
        "admin": true,
        "orgs": [{"org_id": "01M72N8MG00000000000000G01", "employee_id": "01M72N8MG00000000000000M01",
                  "office_ids": ["01M72N8MG00000000000000F01"]}]
    });
    let result: AccountVerifyResult = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(result.session.expose(), "an-opaque-handle");
    assert_eq!(result.orgs[0].office_ids.len(), 1);
    assert!(!format!("{result:?}").contains("an-opaque-handle"));
    assert_eq!(serde_json::to_value(&result).unwrap(), wire);

    // Secrets are non-empty strings, and a wrong type never echoes the value.
    assert!(
        serde_json::from_value::<AccountVerifyParams>(json!({"login": "ada", "password": ""}))
            .is_err()
    );
    let error =
        serde_json::from_value::<AccountVerifyParams>(json!({"login": "ada", "password": 12345}))
            .unwrap_err()
            .to_string();
    assert!(!error.contains("12345"), "{error}");
    assert!(serde_json::from_value::<SessionParams>(json!({})).is_err());
}

#[test]
fn a_grant_comes_back_as_org_proto_writes_it() {
    let grant = json!({
        "account": "01M72N8MG00000000000000A01", "member": "01M72N8MG00000000000000M01",
        "org_id": "01M72N8MG00000000000000G01", "office_id": "01M72N8MG00000000000000F01",
        "channel_id": "01M72N8MG00000000000000C01", "session_id": "01M72N8MG00000000000000S01",
        "exp": 1762766100000u64, "mac": MAC
    });
    let result: SessionGrantResult = serde_json::from_value(json!({"grant": grant})).unwrap();
    assert_eq!(result.grant.claims.exp, 1_762_766_100_000);
    assert!(!format!("{result:?}").contains(MAC));
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({"grant": grant})
    );
    let params: SessionGrantParams = serde_json::from_value(json!({
        "session": "h", "office_id": "01M72N8MG00000000000000F01", "channel_id": "01M72N8MG00000000000000C01"
    }))
    .unwrap();
    assert_eq!(params.channel_id, "01M72N8MG00000000000000C01");
}

#[test]
fn host_op_results_have_three_states() {
    let org = json!({
        "id": "01M72N8MG00000000000000G01", "name": "Acme",
        "created_at": "2026-11-10T12:00:00.000Z", "offices": []
    });
    for wire in [
        json!({"status": "accepted"}),
        json!({"status": "completed", "result": org}),
        json!({"status": "rejected", "refusal": {"code": "already_exists", "message": "Taken."}}),
    ] {
        let result: HostOpResult<org_proto::Organization> =
            serde_json::from_value(wire.clone()).unwrap();
        assert_ne!(result, HostOpResult::Unknown);
        assert_eq!(serde_json::to_value(&result).unwrap(), wire);
    }
    let later: HostOpResult<Empty> =
        serde_json::from_value(json!({"status": "abandoned"})).unwrap();
    assert_eq!(later, HostOpResult::Unknown);
    // It is never sent: writing it fails rather than sending "unknown".
    assert!(serde_json::to_value(&later).is_err());
    let restarted: HostOpResult<Empty> =
        serde_json::from_value(json!({"status": "completed", "result": {}})).unwrap();
    assert_eq!(restarted, HostOpResult::Completed { result: Empty {} });
}

#[test]
fn recovery_states_have_their_wire_names() {
    for (state, name) in [
        (RecoveryState::Pending, "pending"),
        (RecoveryState::Delivered, "delivered"),
        (RecoveryState::Acknowledged, "acknowledged"),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), name);
    }
    assert_eq!(
        serde_json::from_value::<RecoveryState>(json!("shown")).unwrap(),
        RecoveryState::Unknown
    );
    // It is never sent: writing it fails rather than inventing a state.
    assert!(serde_json::to_value(RecoveryState::Unknown).is_err());
}

#[test]
fn channels_and_lists_have_their_wire_shapes() {
    let open: OfficeOpenChannelParams =
        serde_json::from_value(json!({"session": "h", "office_id": "o"})).unwrap();
    assert_eq!(open.office_id, "o");
    assert_eq!(
        serde_json::to_value(OfficeOpenChannelResult {
            channel_id: "01M72N8MG00000000000000C01".into()
        })
        .unwrap(),
        json!({"channel_id": "01M72N8MG00000000000000C01"})
    );
    let all: OfficeListParams = serde_json::from_value(json!({"session": "h"})).unwrap();
    assert!(all.org_id.is_none());
    assert_eq!(serde_json::to_value(&all).unwrap(), json!({"session": "h"}));
}

#[test]
fn tls_fetch_has_two_modes_and_unavailable() {
    let origin = ListenOrigin::parse("https://mac.local:8443").unwrap();
    let https: TlsFetchResult = serde_json::from_value(json!({"ok": {
        "mode": "https", "cert": "-----BEGIN CERTIFICATE-----", "key": "-----BEGIN PRIVATE KEY-----x",
        "origin": "https://mac.local:8443", "hsts": "on"
    }}))
    .unwrap();
    let TlsFetchResult::Https {
        cert,
        key,
        origin: served,
        hsts,
    } = &https
    else {
        panic!("{https:?}");
    };
    assert!(cert.starts_with("-----BEGIN CERTIFICATE"));
    assert_eq!(key.expose(), "-----BEGIN PRIVATE KEY-----x");
    assert_eq!((served, *hsts), (&origin, Hsts::On));
    assert_eq!(https.listen(), Some((ListenMode::Https, &origin, Hsts::On)));
    assert!(!format!("{https:?}").contains("PRIVATE KEY"));

    let wire =
        json!({"ok": {"mode": "http_loopback", "origin": "http://127.0.0.1:8080", "hsts": "off"}});
    let loopback: TlsFetchResult = serde_json::from_value(wire.clone()).unwrap();
    assert!(matches!(
        &loopback,
        TlsFetchResult::HttpLoopback {
            hsts: Hsts::Off,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(&loopback).unwrap(), wire);

    let unavailable: TlsFetchResult =
        serde_json::from_value(json!({"unavailable": {"reason": "hsts_invalid"}})).unwrap();
    assert!(matches!(
        unavailable,
        TlsFetchResult::Unavailable(ListenFailure::HstsInvalid)
    ));
    assert_eq!(unavailable.listen(), None);
}

#[test]
fn tls_fetch_refuses_a_key_where_the_mode_has_none() {
    let ok = |extra: Value| {
        let mut body = json!({"origin": "http://127.0.0.1:8080", "hsts": "off"});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({ "ok": body })
    };
    for bad in [
        ok(json!({"mode": "http_loopback", "key": "k"})),
        ok(json!({"mode": "http_loopback", "cert": "c"})),
        ok(json!({"mode": "https", "key": "k"})),
    ] {
        let error = serde_json::from_value::<TlsFetchResult>(bad)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("\"k\""), "{error}");
    }
    let https = TlsFetchResult::Https {
        cert: "c".into(),
        key: TlsPrivateKey::new("k".into()).unwrap(),
        origin: ListenOrigin::parse("https://mac.local").unwrap(),
        hsts: Hsts::Clear,
    };
    assert_eq!(
        serde_json::to_value(&https).unwrap(),
        json!({"ok": {"mode": "https", "cert": "c", "key": "k", "origin": "https://mac.local", "hsts": "clear"}})
    );
}

fn journaled<P: serde::de::DeserializeOwned + Journaled>(
    method: &str,
    params: &Value,
) -> (String, Vec<u8>) {
    assert_eq!(method, P::METHOD);
    let typed: P = serde_json::from_value(params.clone()).unwrap();
    (
        typed.operation_id().to_owned(),
        fingerprint_input(&typed).unwrap(),
    )
}

#[test]
fn fingerprint_hashes_match_independently_pinned_vectors() {
    fn check<P: serde::de::DeserializeOwned + Journaled>(case: &Value) {
        let op: P = serde_json::from_value(case["stored"]["params"].clone()).unwrap();
        let hash = crate::journal::fingerprint(&op).unwrap();
        let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, case["fingerprint_sha256"].as_str().unwrap());
    }
    let vectors: Value =
        serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    for case in vectors["cases"].as_array().unwrap() {
        match case["method"].as_str().unwrap() {
            "office.restart" => check::<OfficeRestartParams>(case),
            _ => panic!("unhandled vector method"),
        }
    }
}

#[test]
fn an_abandoned_create_keeps_the_pinned_cancelled_refusal() {
    let vectors: Value =
        serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    let wire = vectors["abandoned"]["result"].clone();
    let stored: HostOpResult<Value> = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        stored,
        HostOpResult::Rejected {
            refusal: org_proto::ApiError::new(
                org_proto::ErrorCode::Cancelled,
                "the organization create was cancelled"
            ),
        }
    );
    assert_eq!(serde_json::to_value(stored).unwrap(), wire);
}

/// X-02 §6.3: the same op after a new sign-in by the same account replays; another account or
/// other params is `operation_reused`, and so is an `account.create` whose password doesn't match
/// the row's create-time verifier (a copy of the create's Argon2id hash, which the host checks;
/// `password_verifier` stands for that check).
#[test]
fn journal_vectors_replay_only_the_same_op_for_the_same_account() {
    let doc: Value = serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    for case in doc["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let fingerprint = |side: &Value| match method {
            "office.restart" => journaled::<OfficeRestartParams>(method, side),
            other => panic!("{other}"),
        };
        let (stored_id, stored) = fingerprint(&case["stored"]["params"]);
        let (retry_id, retry) = fingerprint(&case["retry"]["params"]);
        assert_eq!(stored_id, retry_id, "{name}");
        assert_eq!(
            String::from_utf8(stored.clone()).unwrap(),
            case["fingerprint_input"].as_str().unwrap(),
            "{name}"
        );
        // Neither the session nor the operation id is part of the fingerprint.
        let text = String::from_utf8(retry.clone()).unwrap();
        assert!(
            !text.contains("session-handle") && !text.contains(&retry_id),
            "{name}"
        );
        assert!(!text.contains("password"), "{name}: {text}");
        let same_account = case["stored"]["account"] == case["retry"]["account"];
        let outcome = if stored == retry && same_account {
            "replay"
        } else {
            "operation_reused"
        };
        assert_eq!(outcome, case["expect"], "{name}");
        if outcome == "operation_reused" {
            assert_eq!(
                serde_json::from_value::<org_proto::ErrorCode>(json!(outcome)).unwrap(),
                org_proto::ErrorCode::OperationReused
            );
        }
    }
}

/// X-02 §6.2, §6.3: `tls.set`'s fingerprint fields are the SHA-256 of the certificate's and the
/// key's DER, as lowercase hex, never the pair; the expected values come from openssl. A pair
/// with no block to hash has no fingerprint.
#[test]
fn tls_set_vectors_fingerprint_the_der_hashes_only() {
    let doc: Value = serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    let vectors = &doc["tls_set"];
    let cases = vectors["cases"].as_array().unwrap();
    let mut fields = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let params = &case["params"];
        let (operation_id, input) = journaled::<TlsSetParams>("tls.set", params);
        let (cert, key) = (&case["cert_chain_sha256"], &case["key_der_sha256"]);
        for hash in [cert, key] {
            let hash = hash.as_str().unwrap();
            assert!(
                hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "{name}: {hash}"
            );
        }
        // Exactly these two fields, in this order.
        let want = format!(r#"{{"cert_chain_sha256":{cert},"key_der_sha256":{key}}}"#);
        assert_eq!(
            String::from_utf8(input.clone()).unwrap(),
            format!("tls.set\u{0}{want}"),
            "{name}"
        );
        // Never the pair, the session or the operation id.
        let text = String::from_utf8(input).unwrap();
        for secret in ["-----", "session-handle", &operation_id] {
            assert!(!text.contains(secret), "{name}: {text}");
        }
        let key_body: String = params["key"]
            .as_str()
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("-----") && !line.is_empty())
            .collect();
        assert!(!text.contains(&key_body[..16]), "{name}");
        fields.push((params, cert, key));
    }
    // The same text always hashes the same, and another key with the same certificate changes
    // key_der_sha256 only.
    let mut another_key = false;
    for (a, a_cert, a_key) in &fields {
        for (b, b_cert, b_key) in &fields {
            if a["cert"] == b["cert"] {
                assert_eq!(a_cert, b_cert);
                if a["key"] != b["key"] && a_key != b_key {
                    another_key = true;
                }
            }
            if a["key"] == b["key"] {
                assert_eq!(a_key, b_key);
            }
        }
    }
    assert!(another_key);
    // RFC 7468's line ends: LF, CRLF and a lone CR frame the same DER, so the same fingerprint.
    let mut eols = Vec::new();
    for case in vectors["line_ends"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let eol = case["eol"].as_str().unwrap();
        let params = &case["params"];
        for text in [&params["cert"], &params["key"]] {
            let text = text.as_str().unwrap();
            let others = text.replace(eol, "");
            assert!(
                !others.contains(['\r', '\n']),
                "{name}: only {eol:?} ends a line"
            );
        }
        let (_, input) = journaled::<TlsSetParams>("tls.set", params);
        let (cert, key) = (&case["cert_chain_sha256"], &case["key_der_sha256"]);
        assert_eq!(
            String::from_utf8(input).unwrap(),
            format!(
                r#"tls.set{}{{"cert_chain_sha256":{cert},"key_der_sha256":{key}}}"#,
                '\0'
            ),
            "{name}"
        );
        assert_eq!((cert, key), (fields[0].1, fields[0].2), "{name}");
        eols.push(eol);
    }
    assert_eq!(eols, ["\n", "\r\n", "\r"]);
    // A pair the PEM reader refuses has no fingerprint: tls_invalid, never stored.
    for case in vectors["invalid"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let params: TlsSetParams = serde_json::from_value(case["params"].clone()).unwrap();
        let error = params.fingerprint_fields().unwrap_err().to_string();
        assert!(fingerprint_input(&params).is_err(), "{name}");
        assert!(crate::journal::fingerprint(&params).is_err(), "{name}");
        // The error never quotes the pair.
        assert!(
            !error.contains("MII") && !error.contains("-----"),
            "{name}: {error}"
        );
        assert_eq!(case["fingerprint"], "error", "{name}");
        let refusal = TlsRefusal::from(
            pair_fingerprint(&case["params"]["cert"], &case["params"]["key"]).unwrap_err(),
        );
        assert_eq!(code(&refusal), case["expect"].as_str().unwrap(), "{name}");
        assert!(!refusal.is_stored(), "{name}");
    }
}

/// X-02 §6.3: `tls.set`'s journal lookup needs the pair's fingerprint. A known `operation_id`
/// with a pair that has none is `tls_invalid`, unstored, never a replay or `operation_reused`.
#[test]
fn tls_set_lookup_without_a_fingerprint_is_tls_invalid() {
    let doc: Value = serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    let vectors = &doc["tls_set"]["lookup"];
    let (stored_id, stored) = journaled::<TlsSetParams>("tls.set", &vectors["stored"]["params"]);
    let mut seen = Vec::new();
    for retry in vectors["retries"].as_array().unwrap() {
        let name = retry["name"].as_str().unwrap();
        let params: TlsSetParams = serde_json::from_value(retry["params"].clone()).unwrap();
        // The lookup is by operation_id: every retry here names a known one.
        assert_eq!(params.operation_id(), stored_id, "{name}");
        let (fingerprint, outcome) = match fingerprint_input(&params) {
            Err(_) => {
                let refusal = TlsRefusal::from(
                    pair_fingerprint(&retry["params"]["cert"], &retry["params"]["key"])
                        .unwrap_err(),
                );
                assert!(!refusal.is_stored(), "{name}");
                ("error", code(&refusal))
            }
            Ok(input) if input == stored => ("same", "replay".to_owned()),
            Ok(_) => ("other", "operation_reused".to_owned()),
        };
        assert_eq!(fingerprint, retry["fingerprint"], "{name}");
        assert_eq!(outcome, retry["expect"].as_str().unwrap(), "{name}");
        seen.push(outcome);
    }
    for want in ["replay", "operation_reused", "tls_invalid"] {
        assert!(seen.iter().any(|o| o == want), "{want}");
    }
}

/// A vector pair's [`TlsPairFingerprint`], as `tls.set` computes it.
fn pair_fingerprint(
    cert: &Value,
    key: &Value,
) -> Result<TlsPairFingerprint, crate::pem::InvalidPem> {
    let key: TlsPrivateKey = serde_json::from_value(key.clone()).unwrap();
    TlsPairFingerprint::of(cert.as_str().unwrap(), &key)
}

/// A refusal's wire `code`.
fn code<T: serde::Serialize>(refusal: &T) -> String {
    serde_json::to_value(refusal).unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// X-02 §6.2, §6.3: `tls.set`'s journal fields are the pair's [`TlsPairFingerprint`], the one
/// implementation of the DER hashes.
#[test]
fn tls_set_fingerprints_a_pair_by_its_der_hashes() {
    let doc: Value = serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    let vectors = &doc["tls_set"];
    let mut checked = 0;
    for group in ["cases", "line_ends", "invalid"] {
        for case in vectors[group].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let params: TlsSetParams = serde_json::from_value(case["params"].clone()).unwrap();
            match (
                TlsPairFingerprint::of(&params.cert, &params.key),
                params.fingerprint_fields(),
            ) {
                (Ok(pair), Ok(fields)) => {
                    assert_eq!(serde_json::to_string(&pair).unwrap(), fields, "{name}");
                    assert_eq!(
                        pair.cert_chain_sha256(),
                        case["cert_chain_sha256"],
                        "{name}"
                    );
                    assert_eq!(pair.key_der_sha256(), case["key_der_sha256"], "{name}");
                    checked += 1;
                }
                (Err(_), Err(_)) => assert_eq!(group, "invalid", "{name}"),
                (pair, fields) => panic!("{name}: {pair:?} / {fields:?}"),
            }
        }
    }
    assert!(checked >= 9, "{checked}");
}

/// X-02 §5.2: the byte before the descriptor on `host.sock`.
#[test]
fn the_host_sock_marker_is_zero() {
    assert_eq!(HOST_SOCK_MARKER, 0x00);
}

#[test]
fn gateway_rendezvous_lines_have_their_wire_shapes() {
    fn clone_only<T: Clone>() {}
    clone_only::<WebFirstLine>();
    let first = WebFirstLine {
        rendezvous: "/run/user/501/agentic-org/r/0123456789abcdef".into(),
        instance_id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a1".into(),
        release: None,
    };
    let wire = json!({
        "v": 1, "rendezvous": "/run/user/501/agentic-org/r/0123456789abcdef",
        "instance_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a1"
    });
    assert_eq!(serde_json::to_value(&first).unwrap(), wire);
    assert_eq!(serde_json::from_value::<WebFirstLine>(wire).unwrap(), first);
    for bad in [
        json!({"v": 2, "rendezvous": "/r", "instance_id": "i"}),
        json!({"v": 1, "rendezvous": "r", "instance_id": "i"}),
        json!({"v": 1, "rendezvous": "/r"}),
        json!({"v": 1, "rendezvous": "/r", "instance_id": "../x"}),
        json!({"v": 1, "rendezvous": "/r", "instance_id": ""}),
        json!({"v": 1, "rendezvous": "/r", "instance_id": "0190A5D2-7C3E-7A01-8B2C-3D4E5F6071A1"}),
    ] {
        assert!(serde_json::from_value::<WebFirstLine>(bad).is_err());
    }

    let mac = WebReadyForSecrets { landlock: None };
    assert_eq!(
        serde_json::to_value(mac).unwrap(),
        json!({"v": 1, "event": "ready_for_secrets"})
    );
    let linux = WebReadyForSecrets {
        landlock: Some(LandlockStatus {
            abi: 4,
            enforcement: LandlockEnforcement::FullyEnforced,
        }),
    };
    let wire = json!({"v": 1, "event": "ready_for_secrets",
                      "landlock": {"abi": 4, "enforcement": "fully_enforced"}});
    assert_eq!(serde_json::to_value(linux).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<WebReadyForSecrets>(wire).unwrap(),
        linux
    );
    assert!(
        serde_json::from_value::<WebReadyForSecrets>(json!({"v": 1, "event": "ready"})).is_err()
    );

    // The handoff names the transfer socket, then the listener, optional redirect listeners, and carries no key.
    let wire = json!({"v": 1, "fds": ["transfer", "listener"]});
    assert_eq!(serde_json::to_value(WebHandoff::basic()).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<WebHandoff>(wire).unwrap(),
        WebHandoff::basic()
    );
    let with_redirects = WebHandoff {
        http_redirect: true,
        legacy_redirect: true,
    };
    let wire_redirects =
        json!({"v": 1, "fds": ["transfer", "listener", "http_redirect", "legacy_redirect"]});
    assert_eq!(
        serde_json::to_value(with_redirects).unwrap(),
        wire_redirects
    );
    assert_eq!(
        serde_json::from_value::<WebHandoff>(wire_redirects).unwrap(),
        with_redirects
    );
    for bad in [
        json!({"v": 1, "fds": ["listener", "transfer"]}),
        json!({"v": 1, "fds": ["transfer"]}),
        json!({"v": 1, "fds": []}),
        json!({"v": 2, "fds": ["transfer", "listener"]}),
        json!({"v": 1, "fds": ["transfer", "listener", "legacy_redirect", "http_redirect"]}),
        json!({"v": 1, "fds": ["transfer", "listener", "http_redirect", "http_redirect"]}),
    ] {
        assert!(serde_json::from_value::<WebHandoff>(bad).is_err());
    }
}

#[test]
fn listen_config_allows_local_authless_single_choke_point() {
    use crate::listen::{Hsts, ListenConfig};
    let http_loopback: ListenConfig = serde_json::from_str(
        r#"{"address":"127.0.0.1","port":7420,"scheme":"http_loopback","origin":"http://127.0.0.1:7420","hsts":"off"}"#,
    )
    .unwrap();
    assert!(http_loopback.allows_local_authless());
    assert!(!http_loopback.is_local_domain());

    let http_published: ListenConfig = serde_json::from_str(
        r#"{"address":"0.0.0.0","port":7420,"scheme":"http_published","origin":"http://127.0.0.1:7420","hsts":"off"}"#,
    )
    .unwrap();
    assert!(http_published.allows_local_authless());

    let local_domain = ListenConfig::local_domain(Hsts::Off);
    assert!(local_domain.is_local_domain());
    assert!(local_domain.allows_local_authless());

    for disallowed in [
        r#"{"address":"127.0.0.1","port":8443,"scheme":"https","origin":"https://127.0.0.1:8443","hsts":"off"}"#,
        r#"{"address":"0.0.0.0","port":443,"scheme":"https","origin":"https://agentic-org.internal","hsts":"off"}"#,
        r#"{"address":"127.0.0.2","port":443,"scheme":"https","origin":"https://office.example","hsts":"off"}"#,
        r#"{"address":"192.168.1.5","port":8443,"scheme":"https","origin":"https://office.example:8443","hsts":"off"}"#,
    ] {
        let cfg: ListenConfig = serde_json::from_str(disallowed).unwrap();
        assert!(!cfg.is_local_domain(), "{disallowed}");
        assert!(!cfg.allows_local_authless(), "{disallowed}");
    }
}

#[test]
fn passwords_and_keys_stay_redacted() {
    let set_pw: crate::browser_accounts::LinkSetPasswordParams = serde_json::from_value(json!({
        "link": "secret-link-token", "password": "fresh secret", "client_address": "127.0.0.1"
    }))
    .unwrap();
    let printed = format!("{set_pw:?}");
    for secret in ["secret-link-token", "fresh secret"] {
        assert!(!printed.contains(secret), "{printed}");
    }
    let set: TlsSetParams = serde_json::from_value(json!({
        "session": "h", "operation_id": "01M72N8MG00000000000000H03", "cert": "c", "key": "k-secret"
    }))
    .unwrap();
    assert!(!format!("{set:?}").contains("k-secret"));
    assert_eq!(format!("{:?}", set.key), "TlsPrivateKey(<redacted>)");
}

#[test]
fn account_and_recovery_ops_have_their_wire_shapes() {
    let reset: crate::admin::AdminLinkResult = serde_json::from_value(json!({
        "outcome": "reset_password",
        "login": "alex",
        "url": "http://127.0.0.1:7420/set-password#secret-token",
        "expires_at_ms": 1_800_000_000_000_i64
    }))
    .unwrap();
    assert!(!format!("{reset:?}").contains("secret-token"));
    let inspect: crate::browser_accounts::LinkInspectResult = serde_json::from_value(json!({
        "kind": "organization_invite",
        "org_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a1",
        "org_name": "Lumen Labs",
        "member_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a2"
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&inspect).unwrap()["kind"],
        "organization_invite"
    );

    let release: RecoveryReleaseParams =
        serde_json::from_value(json!({"session": "h", "org_id": "o"})).unwrap();
    assert!(!release.redeliver);
    assert_eq!(
        serde_json::to_value(&release).unwrap(),
        json!({"session": "h", "org_id": "o"})
    );
    let again: RecoveryReleaseParams =
        serde_json::from_value(json!({"session": "h", "org_id": "o", "redeliver": true})).unwrap();
    assert!(again.redeliver);
    let code: RecoveryReleaseResult =
        serde_json::from_value(json!({"code": "WXYZ-1234-SECRET"})).unwrap();
    assert_eq!(code.code.expose(), "WXYZ-1234-SECRET");
    assert!(!format!("{code:?}").contains("SECRET"));
    let ack: RecoveryAcknowledgeParams =
        serde_json::from_value(json!({"session": "h", "org_id": "o"})).unwrap();
    assert_eq!(ack.org_id, "o");
}

mod listen_vectors;

/// The gateway's rendezvous lines carry exactly their fields: a key or token a buggy host adds is
/// refused, never silently dropped (as for launch lines).
#[test]
fn gateway_lines_refuse_unknown_fields() {
    let mut first = serde_json::to_value(WebFirstLine {
        rendezvous: "/tmp/agentic-org/rendezvous.sock".into(),
        instance_id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a2".into(),
        release: None,
    })
    .unwrap();
    let mut ready = serde_json::json!({"v": 1, "event": "ready_for_secrets"});
    let mut handoff = serde_json::to_value(WebHandoff::basic()).unwrap();
    // Each decodes as written, so each refusal below is the extra key's alone.
    serde_json::from_value::<WebFirstLine>(first.clone()).unwrap();
    serde_json::from_value::<WebReadyForSecrets>(ready.clone()).unwrap();
    serde_json::from_value::<WebHandoff>(handoff.clone()).unwrap();
    first["db_key"] = serde_json::json!("01".repeat(32));
    ready["grant_key"] = serde_json::json!("secret");
    handoff["app_token"] = serde_json::json!("secret");
    assert!(serde_json::from_value::<WebFirstLine>(first).is_err());
    assert!(serde_json::from_value::<WebReadyForSecrets>(ready).is_err());
    assert!(serde_json::from_value::<WebHandoff>(handoff).is_err());
    // Nested: the Landlock report carries exactly its fields too.
    let landlock = serde_json::json!({"v": 1, "event": "ready_for_secrets",
        "landlock": {"abi": 3, "enforcement": "fully_enforced"}});
    serde_json::from_value::<WebReadyForSecrets>(landlock.clone()).unwrap();
    let mut extra = landlock;
    extra["landlock"]["grant_key"] = serde_json::json!("secret");
    assert!(serde_json::from_value::<WebReadyForSecrets>(extra).is_err());
}

/// X-02 §6.2: the chain is hashed in order, so the same blocks in another order are another
/// chain (another fingerprint), while the key's hash is unchanged.
#[test]
fn a_reordered_chain_fingerprints_differently() {
    let doc: Value = serde_json::from_str(include_str!("../test-vectors/journal.json")).unwrap();
    let case = &doc["tls_set"]["cases"][7]["params"];
    let cert = case["cert"].as_str().unwrap();
    let end = "-----END CERTIFICATE-----\n";
    let split = cert.find(end).unwrap() + end.len();
    let (leaf, rest) = cert.split_at(split);
    assert_eq!(rest.matches("-----BEGIN CERTIFICATE-----").count(), 1);
    let swapped = format!("{rest}{leaf}");
    let original = pair_fingerprint(&case["cert"], &case["key"]).unwrap();
    let reordered = pair_fingerprint(&json!(swapped), &case["key"]).unwrap();
    assert_ne!(original.cert_chain_sha256(), reordered.cert_chain_sha256());
    assert_eq!(original.key_der_sha256(), reordered.key_der_sha256());
}

/// The gateway's Landlock report: each enforcement value has exactly one wire spelling, and
/// round-trips.
#[test]
fn landlock_enforcement_round_trips_every_spelling() {
    for (value, wire) in [
        (LandlockEnforcement::FullyEnforced, "fully_enforced"),
        (LandlockEnforcement::PartiallyEnforced, "partially_enforced"),
        (LandlockEnforcement::NotEnforced, "not_enforced"),
    ] {
        assert_eq!(serde_json::to_value(value).unwrap(), json!(wire));
        assert_eq!(
            serde_json::from_value::<LandlockEnforcement>(json!(wire)).unwrap(),
            value
        );
    }
    assert!(serde_json::from_value::<LandlockEnforcement>(json!("FullyEnforced")).is_err());
}

#[test]
fn web_serving_params_are_closed_and_empty() {
    let params: WebServingParams = serde_json::from_str("{}").unwrap();
    assert_eq!(serde_json::to_value(params).unwrap(), serde_json::json!({}));
    assert!(serde_json::from_str::<WebServingParams>(r#"{"ready":true}"#).is_err());
}

#[test]
fn browser_ops_carry_only_digests_and_hide_passwords() {
    let digest = "ab".repeat(32);
    let params: crate::browser::SessionSignInParams = serde_json::from_value(json!({
        "login": "ada", "password": "correct horse battery", "client_address": "2001:db8::1",
        "cookie_digest": digest, "proof_digest": digest,
        "origin": {"scheme": "https", "host": "org.example", "port": 443},
    }))
    .unwrap();
    assert_eq!(params.cookie_digest.0, [0xab; 32]);
    assert!(!format!("{params:?}").contains("correct horse"));
    // Upper-case or short digests, unknown fields and a raw cookie field are refused.
    for bad in [
        json!({"login": "a", "password": "p", "client_address": "127.0.0.1", "cookie_digest": "AB".repeat(32),
               "proof_digest": digest, "origin": {"scheme": "https", "host": "h", "port": 1}}),
        json!({"login": "a", "password": "p", "client_address": "127.0.0.1", "cookie_digest": "ab",
               "proof_digest": digest, "origin": {"scheme": "https", "host": "h", "port": 1}}),
        json!({"login": "a", "password": "p", "client_address": "127.0.0.1", "cookie_digest": digest,
               "proof_digest": digest, "cookie": "raw", "origin": {"scheme": "https", "host": "h", "port": 1}}),
    ] {
        assert!(serde_json::from_value::<crate::browser::SessionSignInParams>(bad).is_err());
    }
    let register: crate::browser::LinkRegisterParams = serde_json::from_value(json!({
        "link": "secret-token", "login": "ada", "password": "correct horse battery",
        "client_address": "192.0.2.1", "cookie_digest": digest, "proof_digest": digest,
        "origin": {"scheme": "http", "host": "localhost", "port": 8080},
    }))
    .unwrap();
    let shown = format!("{register:?}");
    assert!(!shown.contains("secret-token") && !shown.contains("correct horse"));
    assert_eq!(
        serde_json::to_value(register.proof_digest).unwrap(),
        json!(digest)
    );
}

#[test]
fn host_errors_carry_retry_and_rule_fields_only_when_set() {
    let plain = org_proto::ApiError::new(
        org_proto::ErrorCode::NotAuthorized,
        "authentication refused",
    );
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({"code": "not_authorized", "message": "authentication refused"})
    );
    let limited = serde_json::to_value(org_proto::ApiError::rate_limited(1500)).unwrap();
    assert_eq!(limited["code"], "rate_limited");
    assert_eq!(limited["retry_after_ms"], 1500);
    let rule = serde_json::to_value(org_proto::ApiError::rule("login", "format")).unwrap();
    assert_eq!(
        (
            rule["code"].as_str(),
            rule["field"].as_str(),
            rule["rule"].as_str()
        ),
        (Some("invalid_request"), Some("login"), Some("format"))
    );
    let back: org_proto::ApiError = serde_json::from_value(limited).unwrap();
    assert_eq!(back.retry_after_ms, Some(1500));
}

#[test]
fn cli_approval_wire_shapes_round_trip_and_redact_secrets() {
    let created = CliApprovalCreateResult {
        approval_id: "0193a5c0-0000-7000-8000-000000000001".into(),
        url: OneTimeLinkUrl::new("http://127.0.0.1:7420/cli-approve#secret-approval-tok".into())
            .unwrap(),
        expires_at_ms: 1_762_766_700_000,
    };
    assert!(!format!("{created:?}").contains("secret-approval-tok"));
    let created_json = serde_json::to_value(&created).unwrap();
    let created_back: CliApprovalCreateResult = serde_json::from_value(created_json).unwrap();
    assert_eq!(created_back.url.expose(), created.url.expose());

    let approved = CliApprovalPollResult::Approved {
        session: SessionHandle::new("native-session-secret".into()).unwrap(),
        account: "0193a5c0-0000-7000-8000-000000000002".into(),
        admin: true,
        orgs: vec![],
    };
    assert!(!format!("{approved:?}").contains("native-session-secret"));
    let approved_json = serde_json::to_value(&approved).unwrap();
    assert_eq!(approved_json["status"], "approved");
    let approved_back: CliApprovalPollResult = serde_json::from_value(approved_json).unwrap();
    assert!(matches!(
        approved_back,
        CliApprovalPollResult::Approved { admin: true, .. }
    ));

    for (val, expected) in [
        (CliApprovalPollResult::Pending, "pending"),
        (CliApprovalPollResult::Declined, "declined"),
        (CliApprovalPollResult::Expired, "expired"),
    ] {
        let j = serde_json::to_value(&val).unwrap();
        assert_eq!(j["status"], expected);
    }

    let digest = "ab".repeat(32);
    let decide: crate::browser::BrowserCliApprovalDecideParams = serde_json::from_value(json!({
        "auth": {
            "cookie_digest": digest,
            "proof_digest": digest,
            "origin": {"scheme": "http", "host": "127.0.0.1", "port": 7420}
        },
        "link": "secret-approval-tok",
        "approve": true
    }))
    .unwrap();
    assert!(!format!("{decide:?}").contains("secret-approval-tok"));
}

#[test]
fn local_access_and_tls_enable_wire_shapes_round_trip_and_redact_secrets() {
    use crate::browser::{
        AuthModeChanged, BrowserAuthEnable, BrowserAuthEnableParams, BrowserLocalSession,
        BrowserLocalSessionParams, BrowserOrigin, BrowserTlsEnable, BrowserTlsEnableParams,
        BrowserTlsEnableResult, Digest32, TlsEnableMode,
    };
    use crate::listen::Hsts;
    use crate::organization::BrowserAuth;
    use org_proto::web::ListenScheme;

    assert_eq!(BrowserLocalSession::METHOD, "browser.local_session");
    assert_eq!(BrowserAuthEnable::METHOD, "browser.auth_enable");
    assert_eq!(BrowserTlsEnable::METHOD, "browser.tls_enable");
    assert_eq!(crate::event::AUTH_MODE_CHANGED, "auth.mode_changed");

    let origin = BrowserOrigin {
        scheme: "http".into(),
        host: "127.0.0.1".into(),
        port: 8080,
    };
    let local = BrowserLocalSessionParams {
        origin: origin.clone(),
    };
    let local_json = serde_json::to_value(&local).unwrap();
    let _: BrowserLocalSessionParams = serde_json::from_value(local_json).unwrap();

    let auth_enable = BrowserAuthEnableParams {
        login: "Owner".into(),
        password: Password::new("super-secret-pass".into()).unwrap(),
        client_address: "127.0.0.1".parse().unwrap(),
        cookie_digest: Digest32([0xaa; 32]),
        proof_digest: Digest32([0xbb; 32]),
        origin: origin.clone(),
    };
    assert!(!format!("{auth_enable:?}").contains("super-secret-pass"));
    let auth_json = serde_json::to_value(&auth_enable).unwrap();
    let _: BrowserAuthEnableParams = serde_json::from_value(auth_json).unwrap();

    let tls_supplied = BrowserTlsEnableParams {
        auth: BrowserAuth::local_authless(origin.clone()),
        mode: TlsEnableMode::Supplied {
            cert: "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----".into(),
            key: TlsPrivateKey::new("PRIVATE-KEY-SECRET-BYTES".into()).unwrap(),
        },
        hsts: Some(Hsts::On),
    };
    let debug = format!("{tls_supplied:?}");
    assert!(!debug.contains("PRIVATE-KEY-SECRET-BYTES"));
    assert!(!debug.contains("BEGIN CERTIFICATE"));
    let tls_json = serde_json::to_value(&tls_supplied).unwrap();
    assert_eq!(tls_json["auth"]["local_authless"], true);
    assert_eq!(tls_json["mode"]["mode"], "supplied");
    let _: BrowserTlsEnableParams = serde_json::from_value(tls_json).unwrap();

    let tls_result = BrowserTlsEnableResult {
        scheme: ListenScheme::Https,
        origin: "https://127.0.0.1:8080".into(),
        fingerprint: "sha256:00".into(),
        source: "self_signed".into(),
        restart_required: true,
    };
    let res_json = serde_json::to_value(&tls_result).unwrap();
    assert_eq!(
        serde_json::from_value::<BrowserTlsEnableResult>(res_json).unwrap(),
        tls_result
    );

    let changed = AuthModeChanged { auth_enabled: true };
    let ev_json = serde_json::to_value(&changed).unwrap();
    assert_eq!(
        serde_json::from_value::<AuthModeChanged>(ev_json).unwrap(),
        changed
    );
}
