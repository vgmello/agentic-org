mod attachments;
mod inbox;
mod office_socket;
pub(super) mod retired_work;
mod unserved;

use std::collections::HashMap;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::follow::{self, OrgFeed, Timing};
use crate::live::LiveEvents;
use org_mailbox::testkit::fixture::{
    msg_id, ADA_ID, FAR_HANDLE, GONE_HANDLE, ODD_HANDLE, OFFICE_ID, OWNER_ID, PAT_ID, REMY_ID,
};
use org_mailbox::{cancellation_pair, Mailbox, MemberDirectory};
use org_proto::directory::{
    StatusSet, StatusSetParams, StatusSetResult, Who, WhoParams, WhoResult,
};
use org_proto::msg::{
    MsgBind, MsgBindParams, MsgInbox, MsgInboxParams, MsgRead, MsgReadParams, MsgSend,
    MsgSendParams, MsgWait, MsgWaitParams, KIND_MSG, MAX_HANDLE_BYTES,
};
use org_proto::org::{CommandAccepted, CommandStatus, Position, TeamCreate, TeamCreateParams};
use org_proto::{
    frame, ApiError, ErrorCode, Hello, MemberKind, OfficeRole, OrgSnapshot, Request, Response,
};

use super::connection::{serve_connection, serve_connection_as, serve_connection_with_poll};
use super::held::{CancelOnDrop, Control, Held, Place, Registration};
use super::listener::{run_for_uid, watch};
use super::shared::{deliver_hint, Subscriber};
use super::*;

#[test]
fn grants_invalid_binds_clear_each_prior_binding_without_directory_lookup() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    struct ForbiddenDirectory;
    impl MemberDirectory for ForbiddenDirectory {
        fn resolve_member(
            &self,
            _: &str,
        ) -> Result<Option<(org_proto::Member, org_proto::org::Position)>, org_mailbox::StoreError>
        {
            panic!("input-only bind refusals must not query the directory");
        }
    }
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.directory = Arc::new(ForbiddenDirectory);
    let shared = Shared::new(
        &test_info(),
        Path::new("/unused"),
        ports,
        LaunchAuth::from(org_proto::GrantKey::from_bytes([7; 32])),
    );
    assert!(shared.auth.grant_key() == &org_proto::GrantKey::from_bytes([7; 32]));
    for (params, expected) in [
        (
            serde_json::json!({"app_token":"07".repeat(32)}),
            ErrorCode::InvalidRequest,
        ),
        (
            serde_json::json!({"app_token":"11".repeat(32)}),
            ErrorCode::InvalidRequest,
        ),
        (serde_json::json!({}), ErrorCode::InvalidRequest),
        (
            serde_json::json!({"app_token":"not hex"}),
            ErrorCode::InvalidRequest,
        ),
        // With a member too: the retired field is refused before the member is looked up.
        (
            serde_json::json!({"member":"ada","app_token":"07".repeat(32)}),
            ErrorCode::InvalidRequest,
        ),
        (serde_json::json!({"member":7}), ErrorCode::InvalidRequest),
        (
            serde_json::json!({"member":"office"}),
            ErrorCode::InvalidRequest,
        ),
    ] {
        for mut binding in [
            Binding::Anonymous,
            Binding::Member {
                id: "ada".into(),
                via_grant: false,
            },
        ] {
            let request = Request {
                id: 1,
                method: "msg.bind".into(),
                params: params.clone(),
                principal: None,
            };
            assert_eq!(
                code_of(answer(&request, &shared, &mut binding).outcome),
                expected
            );
            assert_eq!(binding, Binding::Anonymous);
        }
    }
}

#[test]
fn grants_mode_keeps_v1_hello_and_allows_the_tokenless_agent_path() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let legacy = shared(Path::new("/unused"));
    let request = Request::new::<MsgBind>(1, &MsgBindParams::member("ada")).unwrap();
    assert!(matches!(
        answer(&request, &legacy, &mut Binding::Anonymous).outcome,
        org_proto::Outcome::Result(_)
    ));
    let grants = Shared::new(
        &test_info(),
        Path::new("/unused"),
        ports(Box::new(|| Err(SnapshotFailure::Storage))),
        LaunchAuth::from(org_proto::GrantKey::from_bytes([7; 32])),
    );
    let mut binding = Binding::Anonymous;
    let response = answer(&request, &grants, &mut binding);
    assert_eq!(
        response
            .into_result::<MsgBind>()
            .unwrap()
            .member_id
            .as_deref(),
        Some(org_mailbox::testkit::fixture::ADA_ID)
    );
    assert_eq!(
        binding,
        Binding::Member {
            id: org_mailbox::testkit::fixture::ADA_ID.into(),
            via_grant: false
        }
    );
    assert_eq!(
        serde_json::to_value(&grants.hello).unwrap(),
        serde_json::to_value(&legacy.hello).unwrap()
    );
}

#[test]
fn grants_authority_allows_agents_but_refuses_app_and_person_binds_on_the_live_socket() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let shared = Arc::new(Shared::new(
        &test_info(),
        &path,
        ports(Box::new(|| Err(SnapshotFailure::Storage))),
        LaunchAuth::from(org_proto::GrantKey::from_bytes([7; 32])),
    ));
    let (stop, server) = start(&path, &shared);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut client = Client::connect(&path);
        assert!(
            matches!(client.call::<Hello>(&Default::default()), org_proto::Outcome::Result(value)
            if value == serde_json::to_value(&shared.hello).unwrap() && value["api_version"] == 1)
        );
        for (params, expected) in [
            (
                serde_json::json!({"app_token":"07".repeat(32)}),
                ErrorCode::InvalidRequest,
            ),
            (
                serde_json::json!({"app_token":"11".repeat(32)}),
                ErrorCode::InvalidRequest,
            ),
            (serde_json::json!({}), ErrorCode::InvalidRequest),
            (
                serde_json::json!({"app_token":"not hex"}),
                ErrorCode::InvalidRequest,
            ),
            (
                serde_json::json!({"member":"pat","app_token":"07".repeat(32)}),
                ErrorCode::InvalidRequest,
            ),
            (
                serde_json::json!({"member":"ada","app_token":null}),
                ErrorCode::InvalidRequest,
            ),
            (
                serde_json::json!({"member":"pat"}),
                ErrorCode::NotAuthorized,
            ),
            (
                serde_json::json!({"member":"owner"}),
                ErrorCode::NotAuthorized,
            ),
            (serde_json::json!({"member":7}), ErrorCode::InvalidRequest),
            (
                serde_json::json!({"member":"office"}),
                ErrorCode::InvalidRequest,
            ),
        ] {
            assert_eq!(
                code_of(client.ask(|id| Request {
                    id,
                    method: "msg.bind".into(),
                    params,
                    principal: None,
                })),
                expected
            );
            assert_eq!(
                code_of(client.call::<MsgInbox>(&inbox_params())),
                ErrorCode::NotBound
            );
            assert_eq!(code_of(client.team_create()), ErrorCode::NotAuthorized);
        }
        assert!(matches!(
            client.bind(Some("ada"), None),
            org_proto::Outcome::Result(_)
        ));
        assert!(matches!(
            client.call::<MsgInbox>(&inbox_params()),
            org_proto::Outcome::Result(_)
        ));
        assert_eq!(code_of(client.team_create()), ErrorCode::NotAuthorized);
        // Principal-bearing rebinds cannot cancel the active Grants agent's held call.
        let _wait = client.call_later::<MsgWait>(&wait_params());
        until("Grants agent wait is held", || {
            shared.ports.mailbox.as_ref().unwrap().held_waits() == 1
        });
        for principal in office_socket::principal_values() {
            assert_eq!(
                code_of(client.ask(|id| office_socket::with_principal(
                    id,
                    "msg.bind",
                    serde_json::json!({"member":"unknown"}),
                    principal
                ))),
                ErrorCode::NotAuthorized
            );
            assert_eq!(shared.ports.mailbox.as_ref().unwrap().held_waits(), 1);
            assert!(matches!(
                client.call::<MsgInbox>(&inbox_params()),
                org_proto::Outcome::Result(_)
            ));
        }
    }));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    result.unwrap();
}

#[test]
fn an_unbind_preserves_a_racing_watcher_revocation() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let control = Arc::new(Control::default());
    let bound = Mutex::new(HashMap::from([(
        1,
        (
            org_mailbox::testkit::fixture::ADA_ID.to_owned(),
            Arc::clone(&control),
        ),
    )]));
    let mut registration = Registration {
        bound: &bound,
        conn: 1,
        control: Arc::clone(&control),
        member: Some(org_mailbox::testkit::fixture::ADA_ID.to_owned()),
    };
    // The watcher wins after a call's liveness check but before a lookup-failure unbind.
    control.revoked.store(true, Ordering::SeqCst);
    registration.sync(None, None);
    assert!(bound.lock().unwrap().is_empty());
    assert!(control.revoked.load(Ordering::SeqCst));
}

#[test]
fn ticked_reader_repolls_a_missed_eof_at_the_server_call_site() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let (stream, peer) = UnixStream::pair().unwrap();
    drop(peer);
    let shared = shared(Path::new("/unused-test-socket"));
    let polls = std::cell::Cell::new(0);
    serve_connection_with_poll(
        stream,
        &shared,
        1,
        &AtomicBool::new(false),
        org_socket::READ_TICK,
        |fd, _| {
            polls.set(polls.get() + 1);
            if polls.get() == 1 {
                Ok(false)
            } else {
                org_socket::poll_readable(fd, Duration::from_millis(1))
            }
        },
    );
    assert_eq!(polls.get(), 2);
    assert!(shared.bound.lock().unwrap().is_empty());
}

#[test]
fn ticked_reader_observes_server_stop_without_a_shutdown_wakeup() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let (stream, _peer) = UnixStream::pair().unwrap();
    let shared = shared(Path::new("/unused-test-socket"));
    let stopping = AtomicBool::new(false);
    let polls = std::cell::Cell::new(0);
    serve_connection_with_poll(
        stream,
        &shared,
        1,
        &stopping,
        org_socket::READ_TICK,
        |_, _| {
            polls.set(polls.get() + 1);
            stopping.store(true, Ordering::SeqCst);
            Ok(false)
        },
    );
    assert_eq!(polls.get(), 1);
}

#[test]
fn ticked_reader_clears_a_revoked_idle_member_registration() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    let shared = shared(Path::new("/unused-test-socket"));
    let request = Request::new::<MsgBind>(
        1,
        &MsgBindParams::member(org_mailbox::testkit::fixture::ADA_HANDLE),
    )
    .unwrap();
    frame::write_message(&mut peer, &request).unwrap();
    let polls = std::cell::Cell::new(0);
    serve_connection_with_poll(
        stream,
        &shared,
        1,
        &AtomicBool::new(false),
        org_socket::READ_TICK,
        |fd, _| {
            polls.set(polls.get() + 1);
            if polls.get() == 1 {
                org_socket::poll_readable(fd, Duration::from_millis(1))
            } else {
                let bound = shared.bound.lock().unwrap();
                let (member, control) = bound.get(&1).expect("bind must register the member");
                assert_eq!(member, org_mailbox::testkit::fixture::ADA_ID);
                control.revoked.store(true, Ordering::SeqCst);
                Ok(false)
            }
        },
    );
    assert_eq!(polls.get(), 2);
    assert!(shared.bound.lock().unwrap().is_empty());
}

#[test]
fn a_revoked_connection_answers_a_call_that_arrives_before_the_tick_then_closes() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let shared = shared(Path::new("/unused-test-socket"));
    let bind = Request::new::<MsgBind>(
        1,
        &MsgBindParams::member(org_mailbox::testkit::fixture::ADA_HANDLE),
    )
    .unwrap();
    frame::write_message(&mut peer, &bind).unwrap();
    let mut polls = 0;
    serve_connection_with_poll(
        stream,
        &shared,
        1,
        &AtomicBool::new(false),
        org_socket::READ_TICK,
        |fd, _| {
            polls += 1;
            assert!(
                polls <= 2,
                "revoked connection stayed open after its refusal"
            );
            if polls == 2 {
                let bound = shared.bound.lock().unwrap();
                let (member, control) = bound.get(&1).expect("member must be registered");
                assert_eq!(member, org_mailbox::testkit::fixture::ADA_ID);
                control.revoked.store(true, Ordering::SeqCst);
                let call = Request::new::<MsgInbox>(2, &inbox_params()).unwrap();
                frame::write_message(&mut peer, &call).unwrap();
            }
            org_socket::poll_readable(fd, Duration::from_millis(1))
        },
    );
    assert_eq!(polls, 2);
    assert!(shared.bound.lock().unwrap().is_empty());
    let mut responses = BufReader::new(peer);
    let bound = frame::read_message::<Response>(&mut responses)
        .unwrap()
        .unwrap();
    assert_eq!(bound.id, 1);
    assert!(matches!(bound.outcome, org_proto::Outcome::Result(_)));
    let refused = frame::read_message::<Response>(&mut responses)
        .unwrap()
        .unwrap();
    assert_eq!(refused.id, 2);
    assert_eq!(code_of(refused.outcome), ErrorCode::NotBound);
    assert!(frame::read_message::<Response>(&mut responses)
        .unwrap()
        .is_none());
}

#[test]
fn a_rebind_cannot_revive_a_connection_revoked_during_its_directory_lookup() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    struct RevokingDirectory {
        inner: Arc<org_mailbox::testkit::InMemoryDirectory>,
        revoke: Mutex<Option<Arc<Control>>>,
    }
    impl MemberDirectory for RevokingDirectory {
        fn resolve_member(
            &self,
            name: &str,
        ) -> Result<Option<(org_proto::Member, org_proto::Position)>, org_mailbox::StoreError>
        {
            if name == org_mailbox::testkit::fixture::REMY_HANDLE {
                if let Some(control) = self.revoke.lock().unwrap().take() {
                    control.revoked.store(true, Ordering::SeqCst);
                }
            }
            self.inner.resolve_member(name)
        }
    }
    let (mailbox, inner) = messaging();
    let directory = Arc::new(RevokingDirectory {
        inner,
        revoke: Mutex::new(None),
    });
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(mailbox);
    ports.directory = directory.clone();
    let shared = Shared::new(
        &test_info(),
        Path::new("/unused-test-socket"),
        ports,
        launch_key(),
    );
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let bind =
        |id, member: &str| Request::new::<MsgBind>(id, &MsgBindParams::member(member)).unwrap();
    frame::write_message(
        &mut peer,
        &bind(1, org_mailbox::testkit::fixture::ADA_HANDLE),
    )
    .unwrap();
    let mut polls = 0;
    serve_connection_with_poll(
        stream,
        &shared,
        1,
        &AtomicBool::new(false),
        org_socket::READ_TICK,
        |fd, _| {
            polls += 1;
            assert!(polls <= 2, "the rebind erased a watcher revocation");
            if polls == 2 {
                let control = Arc::clone(&shared.bound.lock().unwrap().get(&1).unwrap().1);
                *directory.revoke.lock().unwrap() = Some(control);
                frame::write_message(
                    &mut peer,
                    &bind(2, org_mailbox::testkit::fixture::REMY_HANDLE),
                )
                .unwrap();
            }
            org_socket::poll_readable(fd, Duration::from_millis(1))
        },
    );
    assert_eq!(polls, 2);
    assert!(shared.bound.lock().unwrap().is_empty());
    let mut responses = BufReader::new(peer);
    let first = frame::read_message::<Response>(&mut responses)
        .unwrap()
        .unwrap();
    assert_eq!(first.id, 1);
    assert!(matches!(first.outcome, org_proto::Outcome::Result(_)));
    let refused = frame::read_message::<Response>(&mut responses)
        .unwrap()
        .unwrap();
    assert_eq!(refused.id, 2);
    assert_eq!(code_of(refused.outcome), ErrorCode::NotBound);
    assert!(frame::read_message::<Response>(&mut responses)
        .unwrap()
        .is_none());
}

#[test]
fn hello_cannot_bypass_a_removed_members_per_call_revocation() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::POSITION;
    // X-02 §3 leaves v1 binding revocation intact. No watcher runs here:
    // the hello call itself must discover the missing member and close.
    let (mailbox, directory) = messaging();
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(mailbox);
    ports.directory = directory.clone();
    let shared = Shared::new(
        &test_info(),
        Path::new("/unused-test-socket"),
        ports,
        launch_key(),
    );
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    frame::write_message(
        &mut peer,
        &Request::new::<MsgBind>(1, &MsgBindParams::member("ada")).unwrap(),
    )
    .unwrap();
    let stopping = AtomicBool::new(false);
    let mut polls = 0;
    serve_connection_with_poll(
        stream,
        &shared,
        1,
        &stopping,
        org_socket::READ_TICK,
        |fd, _| {
            polls += 1;
            if polls == 2 {
                directory.remove(ADA_ID, POSITION);
                frame::write_message(
                    &mut peer,
                    &Request::new::<Hello>(2, &Default::default()).unwrap(),
                )
                .unwrap();
            } else if polls > 2 {
                // Bound a broken implementation too, then inspect its actual reply.
                stopping.store(true, Ordering::SeqCst);
                return Ok(false);
            }
            org_socket::poll_readable(fd, Duration::from_millis(1))
        },
    );
    let mut responses = BufReader::new(peer);
    let bound = frame::read_message::<Response>(&mut responses)
        .unwrap()
        .unwrap();
    assert_eq!(bound.id, 1);
    assert!(matches!(bound.outcome, org_proto::Outcome::Result(_)));
    let hello = frame::read_message::<Response>(&mut responses)
        .unwrap()
        .unwrap();
    assert_eq!(hello.id, 2);
    assert_eq!(code_of(hello.outcome), ErrorCode::NotBound);
    assert!(frame::read_message::<Response>(&mut responses)
        .unwrap()
        .is_none());
    assert_eq!(polls, 2);
    assert!(shared.bound.lock().unwrap().is_empty());
}

#[test]
fn hello_cannot_bypass_a_failed_lookup_reset_and_cancellation() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    // X-02 §3 preserves legacy binding failure handling before hello.
    // Drive the real connection directly, without the background watcher.
    let (mailbox, memory) = messaging();
    let directory = Arc::new(FlakyDirectory {
        inner: memory,
        failing: AtomicBool::new(false),
    });
    let feed = Arc::new(FakeFeed::default());
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(mailbox.clone());
    ports.directory = directory.clone();
    ports.feed = Some(Box::new(feed.clone()));
    let shared = Shared::new(
        &test_info(),
        Path::new("/unused-test-socket"),
        ports,
        launch_key(),
    );
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    // The connection starts as pat through a grant: no frame on the office socket binds a
    // person, and only a grant-bound connection subscribes.
    let pat = grant_bound(&shared, "pat");
    let stopping = AtomicBool::new(false);
    let mut polls = 0;
    let mut control = None;
    let mut before = 0;
    let mut ready = false;
    let mut observed = None;
    serve_connection_as(
        stream,
        &shared,
        1,
        &stopping,
        org_socket::READ_TICK,
        |fd, _| {
            polls += 1;
            match polls {
                2 => frame::write_message(
                    &mut peer,
                    &Request::new::<org_proto::Subscribe>(2, &Default::default()).unwrap(),
                )
                .unwrap(),
                3 => frame::write_message(
                    &mut peer,
                    &Request::new::<org_proto::msg::MsgWait>(3, &wait_params()).unwrap(),
                )
                .unwrap(),
                4 => {
                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                    while std::time::Instant::now() < deadline {
                        if mailbox.held_waits() == 1 && feed.waiting.load(Ordering::SeqCst) == 1 {
                            ready = true;
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    let Some(current) = shared
                        .bound
                        .lock()
                        .unwrap()
                        .get(&1)
                        .map(|(_, control)| Arc::clone(control))
                    else {
                        stopping.store(true, Ordering::SeqCst);
                        return Ok(false);
                    };
                    before = current.generation.load(Ordering::SeqCst);
                    control = Some(current);
                    directory.failing.store(true, Ordering::SeqCst);
                    frame::write_message(
                        &mut peer,
                        &Request::new::<Hello>(4, &Default::default()).unwrap(),
                    )
                    .unwrap();
                }
                5 => {
                    let current = control.as_ref().unwrap();
                    observed = Some((
                        current.generation.load(Ordering::SeqCst),
                        shared.bound.lock().unwrap().get(&1).is_none(),
                        current.held.next.lock().unwrap().1.is_empty(),
                    ));
                    // Restore lookup before the next call: otherwise that call
                    // could mask a hello that failed to clear the old binding.
                    directory.failing.store(false, Ordering::SeqCst);
                    frame::write_message(
                        &mut peer,
                        &Request::new::<Who>(5, &Default::default()).unwrap(),
                    )
                    .unwrap();
                }
                6.. => {
                    stopping.store(true, Ordering::SeqCst);
                    return Ok(false);
                }
                _ => {}
            }
            org_socket::poll_readable(fd, Duration::from_millis(1))
        },
        pat,
    );
    let mut reader = BufReader::new(peer);
    let mut responses = Vec::new();
    while let Some(response) = frame::read_message::<Response>(&mut reader).unwrap() {
        responses.push(response);
    }
    responses.sort_by_key(|response| response.id);
    assert_eq!(
        responses.iter().map(|r| r.id).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
    for at in [0, 2] {
        assert!(matches!(
            responses[at].outcome,
            org_proto::Outcome::Result(_)
        ));
    }
    assert!(
        ready,
        "subscription and held wait must be active before hello"
    );
    assert_eq!(
        observed,
        Some((before + 1, true, true)),
        "hello must reset the generation, registration and held calls before the next request"
    );
    assert_eq!(code_of(responses[1].outcome.clone()), ErrorCode::NotBound);
    assert_eq!(code_of(responses[3].outcome.clone()), ErrorCode::NotBound);
    assert_eq!(mailbox.held_waits(), 0);
}

pub(super) fn shared(path: &Path) -> Arc<Shared> {
    Arc::new(Shared::new(
        &test_info(),
        path,
        ports(Box::new(|| Err(SnapshotFailure::Storage))),
        launch_key(),
    ))
}

#[test]
fn org_operation_get_for_an_absent_row_is_not_found_on_a_legacy_connection() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::TempDir::new().unwrap();
    let shared = shared(&dir.path().join("office.sock"));
    let request = Request::new::<org_proto::OperationGet>(
        1,
        &org_proto::OperationGetParams {
            kind: org_proto::OperationKind::Org,
            id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e0".into(),
        },
    )
    .unwrap();
    let response = answer(&request, &shared, &mut Binding::Anonymous);
    assert_eq!(code_of(response.outcome), ErrorCode::NotFound);
}

#[test]
fn operation_get_decodes_kind_and_id_before_dispatch_and_sanitizes_storage_errors() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use serde_json::json;
    let dir = tempfile::TempDir::new().unwrap();
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    ports.operation_get = Box::new(move |_, _| {
        observed.fetch_add(1, Ordering::SeqCst);
        Err("SECRET SQL /private/organization".into())
    });
    let shared = Shared::new(
        &test_info(),
        &dir.path().join("s.sock"),
        ports,
        launch_key(),
    );
    for params in [
        json!({"kind":"unknown","id":"0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e0"}),
        json!({"kind":"org","id":"bad"}),
        json!({"kind":"org","id":"01ARZ3NDEKTSV4RRFFQ69G5FAV"}),
        json!({"kind":"work","id":"bad"}),
        json!({"kind":"org"}),
        json!({"kind":"org","id":7}),
    ] {
        let mut request = Request::new::<org_proto::OperationGet>(
            1,
            &org_proto::OperationGetParams {
                kind: org_proto::OperationKind::Org,
                id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e0".into(),
            },
        )
        .unwrap();
        request.params = params;
        assert_eq!(
            code_of(answer(&request, &shared, &mut Binding::Anonymous).outcome),
            ErrorCode::InvalidRequest
        );
    }
    for kind in [
        org_proto::OperationKind::Work,
        org_proto::OperationKind::Msg,
    ] {
        let request = Request::new::<org_proto::OperationGet>(
            1,
            &org_proto::OperationGetParams {
                kind,
                id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e0".into(),
            },
        )
        .unwrap();
        assert_eq!(
            code_of(answer(&request, &shared, &mut Binding::Anonymous).outcome),
            ErrorCode::Unavailable
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let request = Request::new::<org_proto::OperationGet>(
        1,
        &org_proto::OperationGetParams {
            kind: org_proto::OperationKind::Org,
            id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e0".into(),
        },
    )
    .unwrap();
    let mut owner = Binding::Member {
        id: "owner".into(),
        via_grant: true,
    };
    let response = answer(&request, &shared, &mut owner);
    assert_eq!(code_of(response.outcome.clone()), ErrorCode::StorageError);
    assert!(!serde_json::to_string(&response).unwrap().contains("SECRET"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// The grant key the test offices launch with.
pub(super) fn launch_key() -> org_proto::GrantKey {
    crate::test_support::grant_key()
}

/// Binds a socket at `path` that serves one connection, which starts bound as `member`
/// through a grant ([`grant_bound`]). The connection ends when its client closes it.
pub(super) fn grant_socket(shared: &Arc<Shared>, path: &Path, member: &str) {
    let listener = bind(path).unwrap();
    // The office listener polls; this one-connection socket waits for its client instead.
    listener.set_nonblocking(false).unwrap();
    let shared = Arc::clone(shared);
    let initial = grant_bound(&shared, member);
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let stopping = AtomicBool::new(false);
        serve_connection_as(
            stream,
            &shared,
            u64::MAX - u64::from(std::process::id()),
            &stopping,
            org_socket::READ_TICK,
            org_socket::poll_readable,
            initial,
        );
    });
}

/// The retired `app_token`'s old wire form, which the office socket refuses from anyone.
fn retired_token() -> String {
    "07".repeat(32)
}

/// The binding a host channel gives `member` for one call through a grant signed with the
/// test key: what a grant-bound subscriber is. Checked against `shared`'s launch authority.
fn grant_bound(shared: &Shared, member: &str) -> Binding {
    // A grant names the canonical member id; tests may name a handle ("pat", "owner").
    let member = match shared.ports.directory.resolve_member(member) {
        Ok(Some((found, _))) => found.id,
        _ => member.to_owned(),
    };
    let grant: org_proto::Grant = serde_json::from_value(crate::test_support::signed_grant(
        &member, "ORG1", "office", "channel", "session",
    ))
    .unwrap();
    assert!(shared.auth.verifies(&grant), "the test grant must verify");
    Binding::Member {
        id: grant.claims.member,
        via_grant: true,
    }
}

pub(super) fn test_info() -> org_office::OfficeInfo {
    org_office::OfficeInfo {
        office_id: org_mailbox::testkit::fixture::OFFICE_ID.into(),
        office_name: "HQ".into(),
        role: org_office::OfficeRole::Hq,
        org_id: "ORG1".into(),
        org_name: "Acme".into(),
        created_at: "2026-11-08T12:00:00.000Z".into(),
    }
}

pub(super) fn ports(snapshot: SnapshotFn) -> OfficePorts {
    let (mailbox, directory) = messaging();
    OfficePorts {
        operation_get: Box::new(|_, _| {
            Ok(Err(ApiError::new(
                ErrorCode::NotFound,
                "operation not found",
            )))
        }),
        snapshot,
        projects_list: Box::new(|_| Err("none".to_owned())),
        project_inspect: Box::new(|_| Err("none".to_owned())),
        hiring: None,
        sessions: None,
        run_binding_verifier: None,
        delegation: None,
        external_auth: None,
        record_agent_command: None,
        waiting_messages_counter: None,
        on_message_seen: None,
        on_agent_stop: None,
        hr_message_guard: None,
        submit: Box::new(|_, _, _| Err("none".to_owned())),
        who: Box::new(|_| Err("none".to_owned())),
        status: Box::new(|_, _| Err("none".to_owned())),
        feed: Some(Box::new(Arc::new(FakeFeed::default()))),
        live: Arc::new(LiveEvents::new(Box::new(|| {}))),
        mailbox: Some(mailbox),
        chat: None,
        tasks: None,
        attachments: None,
        git: None,
        github: None,
        reviews: None,
        processes: None,
        docs: None,
        search: None,
        copilot: None,
        costs: None,
        providers: None,
        federation: None,
        tess: None,
        resume: None,
        directory,
    }
}

#[test]
fn operation_get_returns_stored_outcomes_for_each_legacy_binding() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use serde_json::json;
    for outcome in [
        org_proto::OperationOutcome::Committed {
            result: json!({"status":"committed","position":{"epoch":1,"seq":2}}),
        },
        org_proto::OperationOutcome::Rejected {
            refusal: ApiError::new(ErrorCode::InvalidName, "stored \"refusal\""),
        },
        org_proto::OperationOutcome::Unknown,
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
        let stored = outcome.clone();
        ports.operation_get = Box::new(move |_, _| Ok(Ok(stored.clone())));
        let shared = Shared::new(
            &test_info(),
            &dir.path().join("s.sock"),
            ports,
            launch_key(),
        );
        let request = Request::new::<org_proto::OperationGet>(
            1,
            &org_proto::OperationGetParams {
                kind: org_proto::OperationKind::Org,
                id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e0".into(),
            },
        )
        .unwrap();
        for mut binding in [
            Binding::Anonymous,
            Binding::Member {
                id: "agent".into(),
                via_grant: false,
            },
            Binding::Member {
                id: "owner".into(),
                via_grant: true,
            },
        ] {
            let response = answer(&request, &shared, &mut binding);
            if !binding.via_grant() {
                assert_eq!(code_of(response.outcome), ErrorCode::NotFound);
            } else if matches!(outcome, org_proto::OperationOutcome::Unknown) {
                assert_eq!(code_of(response.outcome), ErrorCode::StorageError);
            } else {
                assert_eq!(
                    response.into_result::<org_proto::OperationGet>().unwrap(),
                    outcome
                );
            }
        }
    }
}

#[test]
fn default_dod_setters_refuse_non_grant_office_socket_callers() {
    let dir = tempfile::tempdir().unwrap();
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.tasks = Some(Box::new(|_caller, _via_grant, request| {
        Some(Response {
            id: request.id,
            outcome: org_proto::Outcome::Result(serde_json::json!({"ok": true})),
            waiting_messages: None,
        })
    }));
    let shared = Shared::new(
        &test_info(),
        &dir.path().join("s.sock"),
        ports,
        launch_key(),
    );
    let org_req = Request::new::<org_proto::tasks::OrganizationDefaultDodSet>(
        1,
        &org_proto::tasks::OrganizationDefaultDodSetParams {
            command_id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e1".into(),
            expected_revision: 1,
            default_dod: Some(vec!["Tests pass".into()]),
        },
    )
    .unwrap();
    let proj_req = Request::new::<org_proto::tasks::ProjectDefaultDodSet>(
        2,
        &org_proto::tasks::ProjectDefaultDodSetParams {
            command_id: "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071e2".into(),
            project: "P-1".into(),
            expected_revision: 1,
            default_dod: Some(vec!["Tests pass".into()]),
        },
    )
    .unwrap();
    for request in [&org_req, &proj_req] {
        let mut socket_agent = Binding::Member {
            id: "agent-lead".into(),
            via_grant: false,
        };
        assert_eq!(
            code_of(answer(request, &shared, &mut socket_agent).outcome),
            ErrorCode::NotAuthorized,
            "non-grant caller must be refused on {}",
            request.method
        );
        let mut person_grant = Binding::Member {
            id: "owner".into(),
            via_grant: true,
        };
        assert!(
            matches!(
                answer(request, &shared, &mut person_grant).outcome,
                org_proto::Outcome::Result(_)
            ),
            "verified grant must pass RPC gate on {}",
            request.method
        );
    }
}

/// A mailbox and its directory over the testkit's in-memory store and the fixture members
/// (ada and remy are agents, pat a person, plus the owner), at the fixture's time.
fn messaging() -> (Arc<Mailbox>, Arc<org_mailbox::testkit::InMemoryDirectory>) {
    messaging_with(Arc::new(LiveEvents::new(Box::new(|| {}))))
}

/// The same, with the mailbox's events going to `live`.
fn messaging_with(
    live: Arc<LiveEvents>,
) -> (Arc<Mailbox>, Arc<org_mailbox::testkit::InMemoryDirectory>) {
    use org_mailbox::testkit::fixture::{
        members, ManualClock, INCARNATION, NOW_MS, OFFICE_ID, POSITION,
    };
    use org_mailbox::testkit::{InMemoryDirectory, InMemoryStore};
    use org_mailbox::OfficeIdentity;
    let directory = Arc::new(InMemoryDirectory::new(members(), POSITION));
    let mailbox = Mailbox::new(
        Arc::new(InMemoryStore::new()),
        directory.clone(),
        OfficeIdentity {
            office_id: OFFICE_ID.to_owned(),
            incarnation: INCARNATION.to_owned(),
            is_hq: true,
        },
        Arc::new(ManualClock::new(NOW_MS)),
        live,
    );
    (Arc::new(mailbox), directory)
}

/// A log the test appends to: `push` is a commit. The genesis is at (1, 1).
#[derive(Default)]
struct FakeFeed {
    log: Mutex<Vec<org_proto::org::OrgChangedData>>,
    token: Mutex<u64>,
    woken: std::sync::Condvar,
    /// Makes every read of the log fail.
    broken: std::sync::atomic::AtomicBool,
    /// Followers asleep in `wait` now, and the most there have been at once.
    waiting: AtomicUsize,
    peak_waiting: AtomicUsize,
}

impl FakeFeed {
    fn push(&self, seq: u64) {
        self.push_with(seq, format!("cmd-{seq}"));
    }

    /// An event whose frame is about `size` bytes.
    fn push_big(&self, seq: u64, size: usize) {
        self.push_with(seq, "x".repeat(size));
    }

    /// Wakes the followers without a commit, as a live event's publish does.
    fn wake(&self) {
        *self.token.lock().unwrap() += 1;
        self.woken.notify_all();
    }

    fn push_with(&self, seq: u64, command_id: String) {
        self.log
            .lock()
            .unwrap()
            .push(org_proto::org::OrgChangedData {
                position: org_proto::org::Position { epoch: 1, seq },
                command_id,
                changes: Vec::new(),
                actor: None,
            });
        *self.token.lock().unwrap() += 1;
        self.woken.notify_all();
    }
}

impl OrgFeed for Arc<FakeFeed> {
    fn head(&self) -> Result<org_proto::org::Position, String> {
        let seq = self
            .log
            .lock()
            .unwrap()
            .last()
            .map_or(1, |d| d.position.seq);
        Ok(org_proto::org::Position { epoch: 1, seq })
    }
    fn can_resume_from(&self, after: org_proto::org::Position) -> Result<bool, String> {
        let head = self.head()?;
        Ok(after.epoch == 1 && (1..=head.seq).contains(&after.seq))
    }
    fn changes_after(
        &self,
        after: org_proto::org::Position,
        limit: usize,
    ) -> Result<Vec<org_proto::org::OrgChangedData>, String> {
        if self.broken.load(Ordering::SeqCst) {
            return Err("log unreadable".to_owned());
        }
        Ok(self
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|d| (d.position.epoch, d.position.seq) > (after.epoch, after.seq))
            .take(limit)
            .cloned()
            .collect())
    }
    fn token(&self) -> u64 {
        *self.token.lock().unwrap()
    }
    fn wait(&self, seen: u64, timeout: Duration) -> u64 {
        let now = self.waiting.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak_waiting.fetch_max(now, Ordering::SeqCst);
        let guard = self.token.lock().unwrap();
        let token = *self
            .woken
            .wait_timeout_while(guard, timeout, |t| *t == seen)
            .unwrap()
            .0;
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        token
    }
}

/// Whether `stream` is served: it answers hello. The wait is generous because a loaded machine
/// (a full workspace run) can take seconds to schedule 64 connection threads; a connection
/// the server refuses is closed at once, so that case does not wait for it.
fn hello_ok(stream: &mut UnixStream) -> bool {
    let request = Request::new::<Hello>(1, &org_proto::HelloParams::default()).unwrap();
    if frame::write_message(&mut *stream, &request).is_err() {
        return false;
    }
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    matches!(
        frame::read_message::<Response>(&mut BufReader::new(&*stream)),
        Ok(Some(_))
    )
}

#[test]
fn only_so_many_connections_are_served_and_a_closed_one_gives_its_slot_back() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let listener = bind(&path).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (shared, stop) = (shared(&path), Arc::clone(&stop));
        std::thread::spawn(move || run(&listener, &shared, &|| stop.load(Ordering::SeqCst)))
    };

    let mut held: Vec<UnixStream> = (0..MAX_CONNECTIONS)
        .map(|_| UnixStream::connect(&path).unwrap())
        .collect();
    // All of them are served (each answers hello), so all slots are taken.
    for stream in &mut held {
        assert!(hello_ok(stream));
    }
    // One more is accepted and closed at once, with no answer.
    let mut extra = UnixStream::connect(&path).unwrap();
    assert!(
        !hello_ok(&mut extra),
        "a connection over the limit was served"
    );
    // A slot comes back when a client goes away.
    drop(held.pop());
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    let mut again = loop {
        let mut stream = UnixStream::connect(&path).unwrap();
        if hello_ok(&mut stream) {
            break stream;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the slot of a closed connection never came back"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(hello_ok(&mut again));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

fn shared_with(path: &Path, snapshot: SnapshotFn) -> Arc<Shared> {
    Arc::new(Shared::new(
        &test_info(),
        path,
        ports(snapshot),
        launch_key(),
    ))
}

/// The office each test server serves, by socket path, so a test can open a grant-bound
/// connection on it ([`Client::grant_bound`]).
static SERVED: Mutex<Vec<(std::path::PathBuf, std::sync::Weak<Shared>)>> = Mutex::new(Vec::new());

fn start(path: &Path, shared: &Arc<Shared>) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    SERVED
        .lock()
        .unwrap()
        .push((path.to_owned(), Arc::downgrade(shared)));
    let listener = bind(path).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (shared, stop) = (Arc::clone(shared), Arc::clone(&stop));
        std::thread::spawn(move || run(&listener, &shared, &|| stop.load(Ordering::SeqCst)))
    };
    (stop, server)
}

/// A connection bound as the agent ada (it reads the organization), with nothing left unread.
fn connect_bound(path: &Path) -> UnixStream {
    let mut stream = UnixStream::connect(path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let params = org_proto::msg::MsgBindParams::member("ada");
    let bind = Request::new::<org_proto::msg::MsgBind>(100, &params).unwrap();
    frame::write_message(&mut stream, &bind).unwrap();
    let answer = frame::read_message::<Response>(&mut BufReader::new(&stream))
        .unwrap()
        .unwrap();
    assert!(matches!(answer.outcome, org_proto::Outcome::Result(_)));
    stream
}

fn snapshot_request(id: u64) -> Request {
    Request::new::<org_proto::OrgSnapshotCall>(id, &org_proto::Empty {}).unwrap()
}

#[test]
fn run_does_not_return_while_a_connection_is_still_working_and_does_when_it_is_done() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    // A snapshot that blocks until released: a connection thread busy inside the office.
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (entered, inside) = std::sync::mpsc::channel::<()>();
    let hold = Mutex::new(hold);
    let shared = shared_with(
        &path,
        Box::new(move || {
            let _ = entered.send(());
            let _ = hold.lock().unwrap().recv();
            Err(SnapshotFailure::Storage)
        }),
    );
    let (stop, server) = start(&path, &shared);
    let mut client = connect_bound(&path);
    frame::write_message(&mut client, &snapshot_request(1)).unwrap();
    inside.recv_timeout(Duration::from_secs(5)).unwrap();

    stop.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !server.is_finished(),
        "run returned with a connection still inside the office"
    );

    release.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(Arc::strong_count(&shared), 1);
}

#[test]
fn a_connection_thread_that_panics_closes_its_socket_and_the_server_goes_on() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let shared = shared_with(&path, Box::new(|| panic!("a bug in a handler")));
    let (stop, server) = start(&path, &shared);
    let mut client = connect_bound(&path);
    frame::write_message(&mut client, &snapshot_request(1)).unwrap();
    // The thread panics: the client sees the end of the stream, it does not hang.
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&client);
    assert!(matches!(
        frame::read_message::<Response>(&mut reader),
        Ok(None) | Err(_)
    ));
    // The panicked connection's slot and handle are gone, and a new one is served.
    let mut next = UnixStream::connect(&path).unwrap();
    assert!(hello_ok(&mut next));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn an_answer_too_large_for_a_frame_is_an_error_not_a_dropped_connection() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let shared = shared_with(
        &path,
        Box::new(|| {
            let teams = (0..30_000)
                .map(|n| org_proto::org::Team {
                    id: format!("team-{n}"),
                    slug: format!("team-{n}"),
                    name: "x".repeat(60),
                    owner_team_id: None,
                    lead_member_id: None,
                    version: 1,
                })
                .collect();
            let mut snapshot: OrgSnapshot = serde_json::from_value(serde_json::json!({
                "position": {"epoch": 1, "seq": 1},
                "teams": [], "members": []
            }))
            .unwrap();
            snapshot.teams = teams;
            Ok(snapshot)
        }),
    );
    let (stop, server) = start(&path, &shared);
    let mut client = connect_bound(&path);
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    frame::write_message(&mut client, &snapshot_request(1)).unwrap();
    let mut reader = BufReader::new(&client);
    let answer = frame::read_message::<Response>(&mut reader)
        .unwrap()
        .unwrap();
    assert!(
        matches!(answer.outcome, org_proto::Outcome::Error(_)),
        "{answer:?}"
    );
    // And the connection still works.
    let hello = Request::new::<Hello>(2, &org_proto::HelloParams::default()).unwrap();
    frame::write_message(&mut &client, &hello).unwrap();
    let next = frame::read_message::<Response>(&mut reader)
        .unwrap()
        .unwrap();
    assert!(matches!(next.outcome, org_proto::Outcome::Result(_)));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_live_socket_is_not_replaced_and_a_stale_one_is() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let live = bind(&path).unwrap();
    assert!(bind(&path).is_err(), "a live server's socket was taken");
    drop(live); // the file stays, nobody answers
    assert!(bind(&path).is_ok());
}

// ---- binding and organization commands ---------------------------------------------

/// A server whose `submit` counts the commands it gets and answers with `answer`.
fn serving(
    path: &Path,
    answer: impl Fn() -> Result<Result<CommandAccepted, ApiError>, String> + Send + Sync + 'static,
) -> (
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let submitted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&submitted);
    let (mailbox, directory) = messaging();
    let shared = Arc::new(Shared::new(
        &test_info(),
        path,
        OfficePorts {
            operation_get: Box::new(|_, _| {
                Ok(Err(ApiError::new(
                    ErrorCode::NotFound,
                    "operation not found",
                )))
            }),
            snapshot: Box::new(|| Err(SnapshotFailure::Storage)),
            projects_list: Box::new(|_| Err("none".to_owned())),
            project_inspect: Box::new(|_| Err("none".to_owned())),
            hiring: None,
            sessions: None,
            run_binding_verifier: None,
            delegation: None,
            external_auth: None,
            record_agent_command: None,
            waiting_messages_counter: None,
            on_message_seen: None,
            on_agent_stop: None,
            hr_message_guard: None,
            submit: Box::new(move |_, _, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                answer()
            }),
            who: Box::new(|_| Err("none".to_owned())),
            status: Box::new(|_, _| Err("none".to_owned())),
            feed: Some(Box::new(Arc::new(FakeFeed::default()))),
            live: Arc::new(LiveEvents::new(Box::new(|| {}))),
            mailbox: Some(mailbox),
            chat: None,
            tasks: None,
            attachments: None,
            git: None,
            github: None,
            reviews: None,
            processes: None,
            docs: None,
            search: None,
            copilot: None,
            costs: None,
            providers: None,
            federation: None,
            tess: None,
            resume: None,
            directory,
        },
        launch_key(),
    ));
    let (stop, server) = start(path, &shared);
    (submitted, stop, server)
}

fn committed() -> Result<Result<CommandAccepted, ApiError>, String> {
    Ok(Ok(CommandAccepted {
        status: CommandStatus::Committed,
        position: Some(Position { epoch: 1, seq: 2 }),
        id: None,
        owner_team_id: None,
    }))
}

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next: u64,
}

impl Client {
    fn connect(path: &Path) -> Self {
        Self::from_stream(UnixStream::connect(path).unwrap())
    }

    /// A connection to the office [`start`]ed on `path` that starts bound as `member`
    /// through a grant ([`grant_bound`]), as a host channel binds a person or the owner for
    /// one call. No frame on the office socket binds one; the connection ends when the
    /// client drops.
    fn grant_bound(path: &Path, member: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1 << 40);
        let shared = SERVED
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(served, _)| served == path)
            .and_then(|(_, shared)| shared.upgrade())
            .expect("a test server on this path");
        let (stream, peer) = UnixStream::pair().unwrap();
        let conn = NEXT.fetch_add(1, Ordering::SeqCst);
        let initial = grant_bound(&shared, member);
        std::thread::spawn(move || {
            let stopping = AtomicBool::new(false);
            serve_connection_as(
                stream,
                &shared,
                conn,
                &stopping,
                org_socket::READ_TICK,
                org_socket::poll_readable,
                initial,
            );
        });
        Self::from_stream(peer)
    }

    fn from_stream(stream: UnixStream) -> Self {
        let timeout = stream.set_read_timeout(Some(Duration::from_secs(10)));
        Self::with_timeout_result(stream, timeout)
    }

    fn with_timeout_result(mut stream: UnixStream, timeout: std::io::Result<()>) -> Self {
        if let Err(error) = timeout {
            // Darwin may reject socket options after the server has refused this peer.
            assert_eq!(
                error.raw_os_error(),
                Some(libc::EINVAL),
                "set test client read timeout: {error}"
            );
            stream.set_nonblocking(true).unwrap();
            let closed = std::io::Read::read(&mut stream, &mut [0]);
            stream.set_nonblocking(false).unwrap();
            assert!(
                matches!(closed, Ok(0)),
                "set test client read timeout: {error}; expected peer EOF, got {closed:?}"
            );
        }
        let reader = BufReader::new(stream.try_clone().unwrap());
        Self {
            stream,
            reader,
            next: 0,
        }
    }

    fn ask(&mut self, build: impl FnOnce(u64) -> Request) -> org_proto::Outcome {
        self.next += 1;
        frame::write_message(&mut self.stream, &build(self.next)).unwrap();
        let response = frame::read_message::<Response>(&mut self.reader)
            .unwrap()
            .unwrap();
        assert_eq!(response.id, self.next);
        response.outcome
    }

    /// `msg.bind`. `retired_token` adds the retired `app_token` field, which the typed
    /// params cannot write.
    fn bind(&mut self, member: Option<&str>, retired_token: Option<String>) -> org_proto::Outcome {
        let mut params = serde_json::Map::new();
        if let Some(member) = member {
            params.insert("member".into(), member.into());
        }
        if let Some(token) = retired_token {
            params.insert("app_token".into(), token.into());
        }
        self.ask(|id| Request {
            id,
            method: <MsgBind as org_proto::Call>::METHOD.to_owned(),
            params: params.clone().into(),
            principal: None,
        })
    }

    /// The next message of either kind (an answer has an `id`, an event an `event`).
    fn next_message(&mut self) -> serde_json::Value {
        frame::read_message::<serde_json::Value>(&mut self.reader)
            .unwrap()
            .expect("the connection ended")
    }

    /// The next message if one arrives within `wait`.
    fn message_within(&mut self, wait: Duration) -> Option<serde_json::Value> {
        self.stream.set_read_timeout(Some(wait)).unwrap();
        let got = frame::read_message::<serde_json::Value>(&mut self.reader);
        self.stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        got.ok().flatten()
    }

    /// Nothing arrives within `wait`.
    fn nothing_within(&mut self, wait: Duration) -> bool {
        self.stream.set_read_timeout(Some(wait)).unwrap();
        let got = frame::read_message::<serde_json::Value>(&mut self.reader);
        self.stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        matches!(got, Err(frame::FrameError::Io(e)) if matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ))
    }

    /// The server closed the connection (not merely: nothing arrived in time).
    fn connection_ended(&mut self) -> bool {
        match frame::read_message::<serde_json::Value>(&mut self.reader) {
            Ok(None) => true,
            Err(frame::FrameError::Io(e)) => !matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            _ => false,
        }
    }

    fn subscribe(&mut self, from_seq: Option<u64>) -> org_proto::Outcome {
        let params = org_proto::SubscribeParams {
            from_position: from_seq.map(|seq| org_proto::org::Position { epoch: 1, seq }),
            from_work_position: None,
        };
        self.ask(|id| Request::new::<org_proto::Subscribe>(id, &params).unwrap())
    }

    fn team_create(&mut self) -> org_proto::Outcome {
        self.ask(|id| {
            Request::new::<TeamCreate>(
                id,
                &TeamCreateParams {
                    command_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
                    slug: None,
                    name: "Platform".into(),
                    owner_team_id: None,
                },
            )
            .unwrap()
        })
    }
}

fn code_of(outcome: org_proto::Outcome) -> ErrorCode {
    match outcome {
        org_proto::Outcome::Error(e) => e.code,
        other => panic!("expected an error, got {other:?}"),
    }
}

#[test]
fn an_organization_command_from_a_connection_that_is_not_the_apps_is_refused_before_it_is_read() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (submitted, stop, server) = serving(&path, committed);
    let mut client = Client::connect(&path);

    assert_eq!(code_of(client.team_create()), ErrorCode::NotAuthorized);
    // Params that do not decode are not told apart from good ones to a client that may not
    // send the command at all.
    let garbled = |id| Request {
        id,
        method: "team.create".to_owned(),
        params: serde_json::json!({"nope": 1}),
        principal: None,
    };
    assert_eq!(code_of(client.ask(garbled)), ErrorCode::NotAuthorized);
    // A method this office does not know is still just unknown.
    let unknown = |id| Request {
        id,
        method: "team.fly".to_owned(),
        params: serde_json::json!({}),
        principal: None,
    };
    assert_eq!(code_of(client.ask(unknown)), ErrorCode::UnknownMethod);

    assert_eq!(submitted.load(Ordering::SeqCst), 0);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_failed_bind_unbinds_the_connection() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (submitted, stop, server) = serving(&path, committed);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.bind(Some("ada"), None),
        org_proto::Outcome::Result(_)
    ));
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::StorageError
    );

    // Each bind replaces the last, and a failed one leaves the connection unbound.
    assert_eq!(
        code_of(client.bind(Some("nobody"), None)),
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    assert_eq!(submitted.load(Ordering::SeqCst), 0);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn binds_this_office_does_not_do_are_refused_and_bind_nothing() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_submitted, stop, server) = serving(&path, committed);
    let mut client = Client::connect(&path);

    // Neither a member nor a token; an unknown member; garbled params. Each one is tried from
    // an agent-bound connection too, and leaves it unbound (it can no longer read).
    let garbled = |id| Request {
        id,
        method: "msg.bind".to_owned(),
        params: serde_json::json!({"app_token": "not hex"}),
        principal: None,
    };
    assert_eq!(code_of(client.bind(None, None)), ErrorCode::InvalidRequest);
    client.bind(Some("ada"), None);
    assert_eq!(code_of(client.bind(None, None)), ErrorCode::InvalidRequest);
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    client.bind(Some("ada"), None);
    assert_eq!(
        code_of(client.bind(Some("ana"), None)),
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    client.bind(Some("ada"), None);
    assert_eq!(
        code_of(client.bind(Some("nobody"), None)),
        ErrorCode::NotAuthorized
    );
    // The input-only checks come first: the office is never a member, and a member over
    // the limit is too large, whatever else the call sends.
    for office in ["office", "OFFICE", "Office", " office ", "\toffice\n"] {
        client.bind(Some("ada"), None);
        assert_eq!(
            code_of(client.bind(Some(office), Some(retired_token()))),
            ErrorCode::InvalidRequest,
            "{office}"
        );
        assert_eq!(
            code_of(client.ask(snapshot_request)),
            ErrorCode::NotAuthorized
        );
    }
    client.bind(Some("ada"), None);
    let long = "x".repeat(MAX_HANDLE_BYTES + 1);
    assert_eq!(code_of(client.bind(Some(&long), None)), ErrorCode::TooLarge);
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    // The limit is on the JSON-encoded string, its quotes included.
    let barely_too_long = "x".repeat(MAX_HANDLE_BYTES - 1);
    assert_eq!(
        code_of(client.bind(Some(&barely_too_long), None)),
        ErrorCode::TooLarge
    );
    let longest = "x".repeat(MAX_HANDLE_BYTES - 2);
    assert_eq!(
        code_of(client.bind(Some(&longest), None)),
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    client.bind(Some("ada"), None);
    assert_eq!(code_of(client.ask(garbled)), ErrorCode::InvalidRequest);
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn every_organization_command_is_refused_to_a_connection_that_is_not_the_apps() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_proto::org::*;
    use org_proto::Call;
    let methods = [
        TeamCreate::METHOD,
        TeamRename::METHOD,
        TeamMove::METHOD,
        TeamSetLead::METHOD,
        TeamDelete::METHOD,
        TeamSetTitle::METHOD,
        MemberAddPerson::METHOD,
        MemberAddAgent::METHOD,
        MemberUpdateAgent::METHOD,
        MemberSetAgentStatus::METHOD,
        MemberOffboard::METHOD,
        MemberSetRunMode::METHOD,
        MemberUpdatePerson::METHOD,
        MemberMove::METHOD,
        MemberRemove::METHOD,
        MemberSetReportsTo::METHOD,
        ProjectAddTeam::METHOD,
        ProjectRemoveTeam::METHOD,
    ];
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (submitted, stop, server) = serving(&path, committed);
    let mut client = Client::connect(&path);

    for method in methods {
        let request = |id| Request {
            id,
            method: method.to_owned(),
            params: serde_json::json!({}),
            principal: None,
        };
        assert_eq!(
            code_of(client.ask(request)),
            ErrorCode::NotAuthorized,
            "{method}"
        );
    }

    assert_eq!(submitted.load(Ordering::SeqCst), 0);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn snapshot_pending_is_unavailable_only_after_binding() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let shared = shared_with(&path, Box::new(|| Err(SnapshotFailure::Unavailable)));
    let (stop, server) = start(&path, &shared);
    let mut client = Client::connect(&path);
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::NotAuthorized
    );
    client.bind(Some("ada"), None);
    assert_eq!(
        code_of(client.ask(snapshot_request)),
        ErrorCode::Unavailable
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn the_organization_is_read_only_by_a_bound_connection() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    // The fake office cannot read (`Err`), so reaching it shows as a storage error.
    let (_submitted, stop, server) = serving(&path, committed);
    let mut client = Client::connect(&path);

    let snapshot = |id| snapshot_request(id);
    assert_eq!(code_of(client.ask(snapshot)), ErrorCode::NotAuthorized);
    // Hello stays open: a client learns what it is talking to before it binds.
    assert!(matches!(
        client.ask(|id| Request::new::<Hello>(id, &org_proto::HelloParams::default()).unwrap()),
        org_proto::Outcome::Result(_)
    ));
    client.bind(Some("ada"), None);
    assert_eq!(code_of(client.ask(snapshot)), ErrorCode::StorageError);
    // A failed bind takes the right to read away too.
    client.bind(None, None);
    assert_eq!(code_of(client.ask(snapshot)), ErrorCode::NotAuthorized);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

// ---- subscribe -------------------------------------------------------------------

fn following(path: &Path) -> (Arc<FakeFeed>, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    following_with(path, Timing::default())
}

fn following_with(
    path: &Path,
    timing: Timing,
) -> (Arc<FakeFeed>, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let feed = Arc::new(FakeFeed::default());
    let (mailbox, directory) = messaging();
    let shared = Arc::new(
        Shared::new(
            &test_info(),
            path,
            OfficePorts {
                operation_get: Box::new(|_, _| {
                    Ok(Err(ApiError::new(
                        ErrorCode::NotFound,
                        "operation not found",
                    )))
                }),
                snapshot: Box::new(|| Err(SnapshotFailure::Storage)),
                projects_list: Box::new(|_| Err("none".to_owned())),
                project_inspect: Box::new(|_| Err("none".to_owned())),
                hiring: None,
                sessions: None,
                run_binding_verifier: None,
                delegation: None,
                external_auth: None,
                record_agent_command: None,
                waiting_messages_counter: None,
                on_message_seen: None,
                on_agent_stop: None,
                hr_message_guard: None,
                submit: Box::new(|_, _, _| Err("none".to_owned())),
                who: Box::new(|_| Err("none".to_owned())),
                status: Box::new(|_, _| Err("none".to_owned())),
                feed: Some(Box::new(Arc::clone(&feed))),
                live: Arc::new(LiveEvents::new(Box::new(|| {}))),
                mailbox: Some(mailbox),
                chat: None,
                tasks: None,
                attachments: None,
                git: None,
                github: None,
                reviews: None,
                processes: None,
                docs: None,
                search: None,
                copilot: None,
                costs: None,
                providers: None,
                federation: None,
                tess: None,
                resume: None,
                directory,
            },
            launch_key(),
        )
        .with_timing(timing),
    );
    let (stop, server) = start_grant_bound(path, &shared, OWNER_ID);
    (feed, stop, server)
}

/// Serves `path` like [`run`], except that every connection starts bound as `member`
/// through a grant ([`grant_bound`]): the follow engine's only subscriber. On stop it closes
/// the open connections and joins them.
fn start_grant_bound(
    path: &Path,
    shared: &Arc<Shared>,
    member: &str,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let listener = bind(path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (shared, stop, member) = (Arc::clone(shared), Arc::clone(&stop), member.to_owned());
        std::thread::spawn(move || {
            let mut open = Vec::new();
            let mut threads = Vec::new();
            let mut conn = 0;
            while !stop.load(Ordering::SeqCst) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                open.push(stream.try_clone().unwrap());
                conn += 1;
                let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
                let initial = grant_bound(&shared, &member);
                threads.push(std::thread::spawn(move || {
                    serve_connection_as(
                        stream,
                        &shared,
                        conn,
                        &stop,
                        org_socket::READ_TICK,
                        org_socket::poll_readable,
                        initial,
                    );
                }));
            }
            for stream in &open {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            for thread in threads {
                thread.join().unwrap();
            }
        })
    };
    (stop, server)
}

/// The event's `(seq, position.seq, command_id)`.
fn event_of(message: &serde_json::Value) -> (u64, u64, String) {
    assert_eq!(message["event"], "org.changed", "{message}");
    (
        message["seq"].as_u64().unwrap(),
        message["data"]["position"]["seq"].as_u64().unwrap(),
        message["data"]["command_id"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn subscribing_needs_a_grant_binding_and_says_nothing_else_to_a_connection_without_one() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    // The connection starts grant-bound; a failed bind leaves it unbound, and an agent's
    // binding does not subscribe either.
    let mut client = Client::connect(&path);
    assert_eq!(code_of(client.bind(None, None)), ErrorCode::InvalidRequest);
    assert_eq!(code_of(client.subscribe(None)), ErrorCode::NotAuthorized);
    assert!(matches!(
        client.bind(Some("ada"), None),
        org_proto::Outcome::Result(_)
    ));
    assert_eq!(code_of(client.subscribe(None)), ErrorCode::NotAuthorized);
    // Params that do not decode are not told apart either.
    let garbled = |id| Request {
        id,
        method: "subscribe".to_owned(),
        params: serde_json::json!({"from_position": "nope"}),
        principal: None,
    };
    assert_eq!(code_of(client.ask(garbled)), ErrorCode::NotAuthorized);
    feed.push(2);
    assert!(client.nothing_within(Duration::from_millis(400)));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn live_events_start_after_the_answer_and_count_from_one_on_the_connection() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    feed.push(2); // before the subscription: not sent
    let mut client = Client::connect(&path);

    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));
    assert!(client.nothing_within(Duration::from_millis(300)));
    feed.push(3);
    feed.push(4);

    assert_eq!(event_of(&client.next_message()), (1, 3, "cmd-3".into()));
    assert_eq!(event_of(&client.next_message()), (2, 4, "cmd-4".into()));
    // The connection still answers, between events.
    assert!(matches!(
        client.ask(|id| Request::new::<Hello>(id, &org_proto::HelloParams::default()).unwrap()),
        org_proto::Outcome::Result(_)
    ));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn resuming_sends_what_the_client_missed_in_order_then_goes_live_without_a_repeat() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    // More than one page of log after the position the client holds.
    for seq in 2..=252 {
        feed.push(seq);
    }
    let mut client = Client::connect(&path);

    // The answer comes first, then every missed event, then live ones.
    let answer = client.subscribe(Some(2));
    assert!(
        matches!(answer, org_proto::Outcome::Result(_)),
        "{answer:?}"
    );
    for expected in 3..=252u64 {
        let (seq, position, _) = event_of(&client.next_message());
        assert_eq!((seq, position), (expected - 2, expected));
    }
    feed.push(253);
    assert_eq!(
        event_of(&client.next_message()),
        (251, 253, "cmd-253".into())
    );
    assert!(client.nothing_within(Duration::from_millis(300)));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_position_the_log_cannot_resume_from_is_snapshot_required_and_subscribes_nothing() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    feed.push(2);
    let mut client = Client::connect(&path);

    assert_eq!(
        code_of(client.subscribe(Some(9))),
        ErrorCode::SnapshotRequired
    );
    assert_eq!(
        code_of(client.subscribe(Some(0))),
        ErrorCode::SnapshotRequired
    );
    // The retired work feed: a `from_work_position` is refused while the params decode.
    let work = |id| Request {
        id,
        method: "subscribe".into(),
        principal: None,
        params: serde_json::json!({"from_work_position": {"incarnation": 0, "seq": 0}}),
    };
    assert_eq!(code_of(client.ask(work)), ErrorCode::InvalidRequest);
    // None of them subscribed: nothing is pushed, and a good subscribe still works.
    feed.push(3);
    assert!(client.nothing_within(Duration::from_millis(300)));
    assert!(matches!(
        client.subscribe(Some(2)),
        org_proto::Outcome::Result(_)
    ));
    assert_eq!(event_of(&client.next_message()).1, 3);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_second_subscribe_is_refused_and_does_not_double_the_events() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));

    assert_eq!(code_of(client.subscribe(None)), ErrorCode::InvalidRequest);
    feed.push(2);
    assert_eq!(event_of(&client.next_message()).1, 2);
    assert!(
        client.nothing_within(Duration::from_millis(300)),
        "an event twice"
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_bind_ends_the_subscription_and_a_new_grant_connection_resumes() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));
    feed.push(2);
    assert_eq!(event_of(&client.next_message()).1, 2);

    // A failed bind unbinds the connection: no event reaches it any more.
    client.bind(None, None);
    feed.push(3);
    assert!(client.nothing_within(Duration::from_millis(400)));
    // A new grant-bound connection resumes from what the client last had.
    let mut again = Client::connect(&path);
    assert!(matches!(
        again.subscribe(Some(2)),
        org_proto::Outcome::Result(_)
    ));
    assert_eq!(event_of(&again.next_message()), (1, 3, "cmd-3".into()));
    // A successful bind (as an agent) ends it too.
    assert!(matches!(
        again.bind(Some("ada"), None),
        org_proto::Outcome::Result(_)
    ));
    feed.push(4);
    assert!(again.nothing_within(Duration::from_millis(400)));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_log_that_cannot_be_read_closes_the_subscribers_connection_instead_of_leaving_it_silent() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    let mut client = Client::connect(&path);
    // Subscribing reads the log too, so the failure is switched on after it.
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));
    feed.broken.store(true, Ordering::SeqCst);
    feed.push(2);

    assert!(client.connection_ended());
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn stopping_with_a_subscribed_connection_open_returns_and_closes_it() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_feed, stop, server) = following(&path);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));

    let started = std::time::Instant::now();
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();

    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(client.connection_ended());
}

#[test]
fn a_commit_wakes_the_subscriber_without_waiting_for_the_idle_poll() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    // The poll is far longer than the delivery is allowed to take: only the commit's wake-up
    // can deliver in time. (Stopping waits for the poll, so it is not hours.)
    let timing = Timing {
        idle: Duration::from_secs(6),
        ..Timing::default()
    };
    let (feed, stop, server) = following_with(&path, timing);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));
    std::thread::sleep(Duration::from_millis(300)); // the follower is asleep in `wait`

    let started = std::time::Instant::now();
    feed.push(2);

    assert_eq!(event_of(&client.next_message()).1, 2);
    assert!(started.elapsed() < Duration::from_secs(3));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_client_that_does_not_read_is_dropped_after_the_write_deadline() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use std::io::Read;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let timing = Timing {
        write: Duration::from_millis(500),
        ..Timing::default()
    };
    let (feed, stop, server) = following_with(&path, timing);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));

    // Events far bigger than the socket's buffers, to a client that reads nothing.
    client
        .stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    for seq in 2..=5 {
        feed.push_big(seq, 400_000);
    }
    std::thread::sleep(Duration::from_secs(3));

    // The server gave up on it and closed: draining ends in EOF. (Without a deadline the
    // drain would unblock the server and the stream would never end.)
    let mut sink = Vec::new();
    let ended = client.stream.read_to_end(&mut sink);
    assert!(ended.is_ok(), "{ended:?}");
    assert!(
        sink.len() < 4 * 400_000,
        "everything was sent: {}",
        sink.len()
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_client_that_reads_a_trickle_is_dropped_by_the_deadline_of_the_whole_frame() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use std::io::Read;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let timing = Timing {
        write: Duration::from_secs(1),
        ..Timing::default()
    };
    let (feed, stop, server) = following_with(&path, timing);
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(None),
        org_proto::Outcome::Result(_)
    ));
    feed.push_big(2, 900_000);

    // Some progress every 100 ms (each write call would succeed within a second), but at
    // this pace the frame would take over twenty: the frame's deadline ends it.
    let started = std::time::Instant::now();
    let mut buffer = [0u8; 4096];
    let mut total = 0usize;
    let ended = loop {
        std::thread::sleep(Duration::from_millis(100));
        match client.stream.read(&mut buffer) {
            Ok(0) => break true,
            Ok(n) => total += n,
            Err(_) => break false,
        }
        if started.elapsed() > Duration::from_secs(15) {
            break false;
        }
    };
    assert!(ended, "still connected after {total} bytes");
    assert!(total < 900_000, "the whole frame went out: {total}");
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_rebind_in_the_middle_of_a_replay_ends_it_after_the_events_already_sent() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (feed, stop, server) = following(&path);
    for seq in 2..=2001 {
        feed.push(seq);
    }
    let mut client = Client::connect(&path);
    assert!(matches!(
        client.subscribe(Some(1)),
        org_proto::Outcome::Result(_)
    ));
    // Read part of the replay, then bind again while the follower is still sending.
    let mut last = (0, 0);
    for _ in 0..50 {
        let (n, position, _) = event_of(&client.next_message());
        last = (n, position);
    }
    client.stream.set_nonblocking(false).unwrap();
    let rebind = Request::new::<MsgBind>(900, &MsgBindParams::member("ada")).unwrap();
    frame::write_message(&mut client.stream, &rebind).unwrap();
    // Events already on the wire come first; the bind's answer ends them.
    loop {
        let message = client.next_message();
        if message.get("id") == Some(&serde_json::json!(900)) {
            break;
        }
        let (n, position, _) = event_of(&message);
        assert_eq!(n, last.0 + 1, "a number was skipped");
        last = (n, position);
    }
    // Nothing follows the bind's answer, and a new grant-bound connection resumes from the
    // last position without a gap in the positions.
    assert!(client.nothing_within(Duration::from_millis(400)));
    let mut again = Client::connect(&path);
    assert!(matches!(
        again.subscribe(Some(last.1)),
        org_proto::Outcome::Result(_)
    ));
    let (n, position, _) = event_of(&again.next_message());
    assert_eq!((n, position), (1, last.1 + 1));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

// ---- who -------------------------------------------------------------------------

/// A server whose `who` answers from `answer` and counts its calls.
fn asking(
    path: &Path,
    answer: impl Fn(&WhoParams) -> Result<Result<WhoResult, ApiError>, String> + Send + Sync + 'static,
) -> (
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    let (mailbox, directory) = messaging();
    let shared = Arc::new(Shared::new(
        &test_info(),
        path,
        OfficePorts {
            operation_get: Box::new(|_, _| {
                Ok(Err(ApiError::new(
                    ErrorCode::NotFound,
                    "operation not found",
                )))
            }),
            snapshot: Box::new(|| Err(SnapshotFailure::Storage)),
            projects_list: Box::new(|_| Err("none".to_owned())),
            project_inspect: Box::new(|_| Err("none".to_owned())),
            hiring: None,
            sessions: None,
            run_binding_verifier: None,
            delegation: None,
            external_auth: None,
            record_agent_command: None,
            waiting_messages_counter: None,
            on_message_seen: None,
            on_agent_stop: None,
            hr_message_guard: None,
            submit: Box::new(|_, _, _| Err("none".to_owned())),
            who: Box::new(move |params| {
                counter.fetch_add(1, Ordering::SeqCst);
                answer(params)
            }),
            status: Box::new(|_, _| Err("none".to_owned())),
            feed: Some(Box::new(Arc::new(FakeFeed::default()))),
            live: Arc::new(LiveEvents::new(Box::new(|| {}))),
            mailbox: Some(mailbox),
            chat: None,
            tasks: None,
            attachments: None,
            git: None,
            github: None,
            reviews: None,
            processes: None,
            docs: None,
            search: None,
            copilot: None,
            costs: None,
            providers: None,
            federation: None,
            tess: None,
            resume: None,
            directory,
        },
        launch_key(),
    ));
    let (stop, server) = start(path, &shared);
    (asked, stop, server)
}

fn who_ask(client: &mut Client, params: serde_json::Value) -> org_proto::Outcome {
    client.ask(|id| Request {
        id,
        method: "who".to_owned(),
        params,
        principal: None,
    })
}

#[test]
fn who_is_for_a_bound_connection_and_an_unbound_one_is_not_bound_before_its_params_are_read() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (asked, stop, server) = asking(&path, |_| Ok(Ok(WhoResult { members: vec![] })));
    let mut client = Client::connect(&path);

    assert_eq!(
        code_of(who_ask(&mut client, serde_json::json!({}))),
        ErrorCode::NotBound
    );
    assert_eq!(
        code_of(who_ask(&mut client, serde_json::json!({"kind": 7}))),
        ErrorCode::NotBound
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    client.bind(Some("ada"), None);
    let org_proto::Outcome::Result(value) = who_ask(&mut client, serde_json::json!({})) else {
        panic!("a bound connection was refused")
    };
    assert_eq!(value["members"], serde_json::json!([]));
    // Params that do not decode are told to a bound connection.
    assert_eq!(
        code_of(who_ask(&mut client, serde_json::json!({"kind": 7}))),
        ErrorCode::InvalidRequest
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    // A failed bind takes the right away.
    client.bind(None, None);
    assert_eq!(
        code_of(who_ask(&mut client, serde_json::json!({}))),
        ErrorCode::NotBound
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn what_who_answers_is_what_the_caller_gets() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let (_asked, stop, server) = asking(&path, move |params| {
        match seen.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(params.member.as_deref(), Some("pixel"));
                assert_eq!(params.team.as_deref(), Some("t1"));
                Ok(Err(ApiError::new(ErrorCode::NotFound, "no such member")))
            }
            _ => Err("disk on fire at /secret/path".to_owned()),
        }
    });
    let mut client = Client::connect(&path);
    client.bind(Some("ada"), None);

    // A refusal keeps its code; a storage failure is a fixed text, not the cause.
    assert_eq!(
        code_of(who_ask(
            &mut client,
            serde_json::json!({"member": "pixel", "team": "t1"})
        )),
        ErrorCode::NotFound
    );
    let org_proto::Outcome::Error(error) = who_ask(&mut client, serde_json::json!({})) else {
        panic!("expected an error")
    };
    assert_eq!(error.code, ErrorCode::StorageError);
    assert!(!error.message.contains("secret"), "{}", error.message);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

// ---- messaging: member binds and the msg.* calls ---------------------------------------

/// A server over the fixture members that accepts any organization command, and the mailbox
/// it runs on.
fn messaging_server(path: &Path) -> (Arc<Mailbox>, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let (mailbox, _, stop, server) = messaging_server_with_directory(path);
    (mailbox, stop, server)
}

/// The same, with the directory the test may change under the server.
fn messaging_server_with_directory(
    path: &Path,
) -> (
    Arc<Mailbox>,
    Arc<org_mailbox::testkit::InMemoryDirectory>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let (mailbox, directory) = messaging();
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.submit = Box::new(|_, _, _| committed());
    ports.mailbox = Some(Arc::clone(&mailbox));
    ports.directory = directory.clone();
    let shared = Arc::new(Shared::new(&test_info(), path, ports, launch_key()));
    let (stop, server) = start(path, &shared);
    (mailbox, directory, stop, server)
}

/// Waits for `condition`, and fails (instead of hanging the suite) if it never comes.
fn until(what: &str, condition: impl Fn() -> bool) {
    let limit = std::time::Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(std::time::Instant::now() < limit, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn send_params(n: u32, to: &str, body: &str) -> MsgSendParams {
    MsgSendParams {
        id: msg_id(n),
        to: to.to_owned(),
        kind: KIND_MSG.to_owned(),
        priority: None,
        subject: None,
        body: body.to_owned(),
        meta: Default::default(),
        reply_to: None,
        attachment_ids: Vec::new(),
    }
}

fn inbox_params() -> MsgInboxParams {
    MsgInboxParams {
        include_all: false,
        from: None,
        thread_id: None,
        cursor: None,
        limit: None,
    }
}

impl Client {
    fn call<C: org_proto::Call>(&mut self, params: &C::Params) -> org_proto::Outcome {
        self.ask(|id| Request::new::<C>(id, params).unwrap())
    }

    /// Sends a call without waiting for its answer; the id it will answer with.
    fn call_later<C: org_proto::Call>(&mut self, params: &C::Params) -> u64 {
        self.next += 1;
        frame::write_message(
            &mut self.stream,
            &Request::new::<C>(self.next, params).unwrap(),
        )
        .unwrap();
        self.next
    }

    /// The next answer, whichever call it is for.
    fn answer(&mut self) -> Response {
        frame::read_message::<Response>(&mut self.reader)
            .unwrap()
            .expect("the connection ended")
    }

    fn bound_as(path: &Path, member: &str) -> Self {
        if member == "pat" || member == "owner" {
            return Self::grant_bound(path, member);
        }
        let mut client = Client::connect(path);
        assert!(
            matches!(
                client.bind(Some(member), None),
                org_proto::Outcome::Result(_)
            ),
            "{member} binds"
        );
        client
    }
}

#[test]
fn an_agent_binds_without_a_token_by_handle_or_id_and_is_told_who_it_is() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, stop, server) = messaging_server(&path);
    let mut client = Client::connect(&path);
    for name in ["ada", "ADA", " ada ", ADA_ID] {
        let org_proto::Outcome::Result(value) = client.bind(Some(name), None) else {
            panic!("{name} should bind")
        };
        assert_eq!(value["member_id"], ADA_ID, "{name}");
        assert_eq!(value["office_id"], OFFICE_ID);
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_bind_that_the_contract_refuses_says_which_way_and_leaves_the_connection_unbound() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, stop, server) = messaging_server(&path);
    let mut client = Client::connect(&path);
    let unbound = |client: &mut Client| {
        code_of(client.call::<MsgInbox>(&inbox_params())) == ErrorCode::NotBound
    };

    // The retired token is a mistake in the call, not a refusal of the member.
    assert_eq!(
        code_of(client.bind(Some("ada"), Some(retired_token()))),
        ErrorCode::InvalidRequest
    );
    assert!(unbound(&mut client));
    // Every `not_authorized` bind of a member says the same words, so the text tells a
    // person's handle from an unknown one no more than the code does.
    let text_of = |outcome| match outcome {
        org_proto::Outcome::Error(e) => e.message,
        other => panic!("expected an error, got {other:?}"),
    };
    assert_eq!(
        text_of(client.bind(Some("pat"), None)),
        text_of(client.bind(Some("nobody"), None))
    );
    // A person or the owner never binds on the office socket: they act only through a
    // host channel's grant. The retired token changes nothing but the code: it is refused
    // as a malformed call before the member is looked at.
    for who in ["pat", "owner"] {
        assert_eq!(
            code_of(client.bind(Some(who), None)),
            ErrorCode::NotAuthorized,
            "{who}"
        );
        assert_eq!(
            code_of(client.bind(Some(who), Some(retired_token()))),
            ErrorCode::InvalidRequest,
            "{who}"
        );
        assert!(unbound(&mut client));
    }
    // An unknown member, an offboarded or unknown-status agent, and one of another office
    // fail closed, the same way.
    for name in ["nobody", GONE_HANDLE, ODD_HANDLE, FAR_HANDLE, "", "   "] {
        assert_eq!(
            code_of(client.bind(Some(name), None)),
            ErrorCode::NotAuthorized,
            "{name:?}"
        );
        assert!(unbound(&mut client), "{name:?}");
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn an_office_run_agent_cannot_bind_yet_and_a_member_removed_after_binding_is_not_bound() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::{members, POSITION};
    use org_proto::RunMode;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, directory, stop, server) = messaging_server_with_directory(&path);
    let mut client = Client::connect(&path);

    // An agent with a run mode (`Unknown` included) is office-run and needs a session token,
    // which this office does not issue yet: it fails closed.
    let mut run = members().into_iter().find(|m| m.id == ADA_ID).unwrap();
    for mode in [RunMode::AlwaysOn, RunMode::OnCall, RunMode::Unknown] {
        run.agent.as_mut().unwrap().run_mode = Some(mode);
        directory.upsert(run.clone(), POSITION);
        assert_eq!(
            code_of(client.bind(Some("ada"), None)),
            ErrorCode::NotAuthorized,
            "{mode:?}"
        );
    }
    run.agent.as_mut().unwrap().run_mode = None;
    directory.upsert(run, POSITION);
    assert!(matches!(
        client.bind(Some("ada"), None),
        org_proto::Outcome::Result(_)
    ));
    assert!(matches!(
        client.call::<MsgInbox>(&inbox_params()),
        org_proto::Outcome::Result(_)
    ));
    // Moved out of the organization after it bound: its next call is `not_bound`.
    directory.remove(ADA_ID, POSITION);
    assert_eq!(
        code_of(client.call::<MsgInbox>(&inbox_params())),
        ErrorCode::NotBound
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_connection_closes_when_its_member_stops_being_bindable() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::{members, POSITION};
    use org_proto::{AgentStatus, RunMode};
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, directory, stop, server) = messaging_server_with_directory(&path);
    let ada = || members().into_iter().find(|m| m.id == ADA_ID).unwrap();
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    };

    // A confirmed revocation found by a call closes just as the watcher path does.
    for change in 0..3 {
        let mut client = Client::bound_as(&path, "ada");
        let held = client.call_later::<org_proto::msg::MsgWait>(&wait);
        until("a wait is held", || _mailbox.held_waits() > 0);
        let mut changed = ada();
        match change {
            0 => changed.agent.as_mut().unwrap().run_mode = Some(RunMode::OnCall),
            1 => changed.agent.as_mut().unwrap().status = AgentStatus::Offboarded,
            _ => directory.remove(ADA_ID, POSITION),
        }
        if change < 2 {
            directory.upsert(changed, POSITION);
        }
        let who = client.call_later::<org_proto::directory::Who>(&Default::default());
        // The call and held wait both receive `not_bound`, in either order, then EOF.
        let mut got = std::collections::BTreeMap::new();
        for _ in 0..2 {
            let answer = client.answer();
            got.insert(answer.id, code_of(answer.outcome));
        }
        assert_eq!(
            got,
            [(held, ErrorCode::NotBound), (who, ErrorCode::NotBound),]
                .into_iter()
                .collect(),
            "change {change}"
        );
        assert!(frame::read_message::<Response>(&mut client.reader)
            .unwrap()
            .is_none());
        // A new connection still cannot bind the revoked member.
        let mut refused = Client::connect(&path);
        assert_eq!(
            code_of(refused.bind(Some("ada"), None)),
            ErrorCode::NotAuthorized
        );
        directory.upsert(ada(), POSITION);
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_removed_members_id_that_is_another_members_handle_does_not_keep_the_connection_bound() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::POSITION;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, directory, stop, server) = messaging_server_with_directory(&path);
    // The fixture's shadow agent has pat's id as its handle: once pat is gone, pat's id
    // names the shadow, who is bindable but not pat.
    let mut client = Client::bound_as(&path, "pat");
    directory.remove(PAT_ID, POSITION);
    assert_eq!(
        code_of(who_ask(&mut client, serde_json::json!({}))),
        ErrorCode::NotBound
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_message_goes_from_the_bound_member_to_the_other_and_reads_once() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, stop, server) = messaging_server(&path);
    let mut ada = Client::bound_as(&path, "ada");
    let mut remy = Client::bound_as(&path, "remy");

    let org_proto::Outcome::Result(sent) = ada.call::<MsgSend>(&send_params(1, "remy", "hi"))
    else {
        panic!("the send is accepted")
    };
    assert_eq!(sent["id"], msg_id(1));
    // The sender sees nothing in its own inbox; the recipient sees the header.
    let org_proto::Outcome::Result(own) = ada.call::<MsgInbox>(&inbox_params()) else {
        panic!("inbox")
    };
    assert_eq!(own["headers"].as_array().unwrap().len(), 0);
    let org_proto::Outcome::Result(theirs) = remy.call::<MsgInbox>(&inbox_params()) else {
        panic!("inbox")
    };
    assert_eq!(theirs["headers"][0]["from_member_id"], ADA_ID);
    assert_eq!(theirs["headers"][0]["to_member_id"], REMY_ID);

    let read = MsgReadParams { id: None };
    let org_proto::Outcome::Result(got) = remy.call::<MsgRead>(&read) else {
        panic!("read")
    };
    assert_eq!(got["message"]["body"], "hi");
    let org_proto::Outcome::Result(again) = remy.call::<MsgRead>(&read) else {
        panic!("read")
    };
    assert!(again["message"].is_null() || again.get("message").is_none());
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn who_a_call_acts_as_is_the_binding_and_never_a_field_of_the_call() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, stop, server) = messaging_server(&path);
    let mut ada = Client::bound_as(&path, "ada");
    // A `from` in the params is not read: the decoder refuses unknown fields or ignores
    // them, and the message is ada's either way.
    let forged = Request {
        id: 0,
        method: "msg.send".to_owned(),
        params: serde_json::json!({
            "id": msg_id(2), "to": "remy", "kind": "msg", "body": "x",
            "from": "pat", "from_member_id": PAT_ID
        }),
        principal: None,
    };
    let sent = ada.ask(|id| Request { id, ..forged });
    let mut remy = Client::bound_as(&path, "remy");
    let org_proto::Outcome::Result(theirs) = remy.call::<MsgInbox>(&inbox_params()) else {
        panic!("inbox")
    };
    let headers = theirs["headers"].as_array().unwrap();
    match sent {
        // Accepted: the extra fields were not read, and the message is ada's.
        org_proto::Outcome::Result(_) => {
            assert_eq!(headers.len(), 1);
            assert_eq!(headers[0]["from_member_id"], ADA_ID);
        }
        // Refused: nothing was sent.
        org_proto::Outcome::Error(e) => {
            assert_eq!(e.code, ErrorCode::InvalidRequest);
            assert!(headers.is_empty());
        }
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn messaging_needs_a_member_binding_and_an_app_wide_one_is_not_a_member() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, stop, server) = messaging_server(&path);
    let mut client = Client::connect(&path);
    let wait = MsgWaitParams {
        timeout_ms: 10,
        from: None,
        urgent_only: false,
        after_seq: None,
    };
    let calls = |client: &mut Client| {
        [
            code_of(client.call::<MsgSend>(&send_params(3, "remy", "x"))),
            code_of(client.call::<MsgInbox>(&inbox_params())),
            code_of(client.call::<MsgRead>(&MsgReadParams { id: None })),
            code_of(client.call::<org_proto::msg::MsgWait>(&wait)),
        ]
    };
    assert_eq!(calls(&mut client), [ErrorCode::NotBound; 4]);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_bad_param_is_told_in_fixed_words_that_do_not_echo_the_body() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, stop, server) = messaging_server(&path);
    let mut ada = Client::bound_as(&path, "ada");
    let org_proto::Outcome::Error(error) = ada.ask(|id| Request {
        id,
        method: "msg.send".to_owned(),
        params: serde_json::json!({
            "id": msg_id(4), "to": "remy", "kind": "msg", "body": "x",
            "priority": "SECRET-BODY"
        }),
        principal: None,
    }) else {
        panic!("a refusal")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(!error.message.contains("SECRET"), "{}", error.message);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_held_wait_is_answered_when_a_message_arrives_while_the_connection_keeps_answering() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, stop, server) = messaging_server(&path);
    let mut remy = Client::bound_as(&path, "remy");
    let mut ada = Client::bound_as(&path, "ada");
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    };
    let held = remy.call_later::<org_proto::msg::MsgWait>(&wait);
    // The wait is registered before anything is sent to it.
    until("a wait is held", || mailbox.held_waits() > 0);
    // The same connection still answers.
    assert!(matches!(
        remy.call::<MsgInbox>(&inbox_params()),
        org_proto::Outcome::Result(_)
    ));
    ada.call::<MsgSend>(&send_params(5, "remy", "wake up"));
    let answer = remy.answer();
    assert_eq!(answer.id, held);
    let org_proto::Outcome::Result(value) = answer.outcome else {
        panic!("the wait ends with the message")
    };
    assert_eq!(value["message"]["body"], "wake up");
    assert_eq!(mailbox.held_waits(), 0);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_held_wait_with_after_seq_skips_older_unread_and_wakes_on_new_message() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, stop, server) = messaging_server(&path);
    let mut remy = Client::bound_as(&path, "remy");
    let mut ada = Client::bound_as(&path, "ada");
    // Deliver one unread message first and learn its local_seq without marking it read.
    let org_proto::Outcome::Result(sent1) = ada.call::<MsgSend>(&send_params(11, "remy", "first"))
    else {
        panic!("first send failed");
    };
    let seq1 = sent1["local_seq"].as_u64().expect("local_seq");
    // A cursored wait strictly after seq1 must hold (not immediately return the older unread msg).
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: Some(seq1),
    };
    let held = remy.call_later::<org_proto::msg::MsgWait>(&wait);
    until("cursored wait is held despite older unread", || {
        mailbox.held_waits() > 0
    });
    // Sending a second message immediately wakes the held wait with the new message.
    ada.call::<MsgSend>(&send_params(12, "remy", "second"));
    let answer = remy.answer();
    assert_eq!(answer.id, held);
    let org_proto::Outcome::Result(value) = answer.outcome else {
        panic!("cursored wait did not return second message");
    };
    assert_eq!(value["message"]["body"], "second");
    assert!(value["message"]["header"]["local_seq"].as_u64().unwrap() > seq1);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_bind_ends_the_held_wait_of_the_binding_before_it_with_not_bound() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, stop, server) = messaging_server(&path);
    let mut remy = Client::bound_as(&path, "remy");
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    };
    let held = remy.call_later::<org_proto::msg::MsgWait>(&wait);
    until("a wait is held", || mailbox.held_waits() > 0);
    // A failed bind counts too.
    let rebind = remy.call_later::<MsgBind>(&MsgBindParams::member("nobody"));
    let mut answers = [remy.answer(), remy.answer()];
    answers.sort_by_key(|answer| answer.id);
    assert_eq!(answers[0].id, held);
    assert_eq!(code_of(answers[0].outcome.clone()), ErrorCode::NotBound);
    assert_eq!(answers[1].id, rebind);
    assert_eq!(
        code_of(answers[1].outcome.clone()),
        ErrorCode::NotAuthorized
    );
    assert_eq!(mailbox.held_waits(), 0);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_connection_that_closes_with_waits_held_leaves_none_behind_and_the_server_stops() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, stop, server) = messaging_server(&path);
    let mut remy = Client::bound_as(&path, "remy");
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    };
    remy.call_later::<org_proto::msg::MsgWait>(&wait);
    remy.call_later::<org_proto::msg::MsgWait>(&wait);
    until("two waits are held", || mailbox.held_waits() >= 2);
    drop(remy);
    until("no wait is held", || mailbox.held_waits() == 0);
    // And one still held when the server stops does not keep it from stopping.
    let mut again = Client::bound_as(&path, "remy");
    again.call_later::<org_proto::msg::MsgWait>(&wait);
    until("a wait is held", || mailbox.held_waits() > 0);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    assert_eq!(mailbox.held_waits(), 0);
}

#[test]
fn rebinding_gives_the_held_places_back_at_once() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, stop, server) = messaging_server(&path);
    let mut remy = Client::bound_as(&path, "remy");
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    };
    for _ in 0..MAX_HELD {
        remy.call_later::<org_proto::msg::MsgWait>(&wait);
    }
    until("all are held", || mailbox.held_waits() >= MAX_HELD);
    // Bind again and wait at once: the places of the cancelled calls are free already.
    let rebind = remy.call_later::<MsgBind>(&MsgBindParams::member("remy"));
    let fresh = remy.call_later::<org_proto::msg::MsgWait>(&wait);
    let mut ended = 0;
    let mut rebound = false;
    while ended < MAX_HELD || !rebound {
        let answer = remy.answer();
        if answer.id == rebind {
            rebound = true;
        } else {
            assert_ne!(answer.id, fresh, "the new wait is held, not answered");
            assert_eq!(code_of(answer.outcome), ErrorCode::NotBound);
            ended += 1;
        }
    }
    until("only the new wait is held", || mailbox.held_waits() == 1);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn the_places_of_held_calls_are_counted_freed_and_cancelled_with_their_guard() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let held = Held::default();
    let mut cancellations = Vec::new();
    for _ in 0..MAX_HELD {
        let (handle, cancellation) = cancellation_pair();
        cancellations.push(cancellation);
        assert!(held.start(handle).is_some());
    }
    let (handle, _extra) = cancellation_pair();
    assert!(held.start(handle).is_none(), "the cap");
    {
        // The guard ends them all, as when the connection's thread panics.
        let _guard = CancelOnDrop(&held);
    }
    assert!(cancellations.iter().all(|c| c.is_cancelled()));
    let (handle, _fresh) = cancellation_pair();
    let number = held.start(handle).expect("the places are free again");
    {
        let _place = Place(&held, number);
    }
    // A place given back is taken again.
    for _ in 0..MAX_HELD {
        let (handle, _) = cancellation_pair();
        assert!(held.start(handle).is_some());
    }
}

#[test]
fn at_most_sixteen_waits_are_held_on_a_connection() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, stop, server) = messaging_server(&path);
    let mut remy = Client::bound_as(&path, "remy");
    let wait = MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    };
    for _ in 0..MAX_HELD {
        remy.call_later::<org_proto::msg::MsgWait>(&wait);
    }
    until("all are held", || mailbox.held_waits() >= MAX_HELD);
    let extra = remy.call_later::<org_proto::msg::MsgWait>(&wait);
    let answer = remy.answer();
    assert_eq!(answer.id, extra);
    assert_eq!(code_of(answer.outcome), ErrorCode::Unavailable);
    assert_eq!(mailbox.held_waits(), MAX_HELD);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

// ---- status.set ------------------------------------------------------------------------

type StatusLog = Arc<Mutex<Vec<(String, StatusSetParams)>>>;

/// A server whose `status.set` records who asked and echoes the text back.
fn status_server(path: &Path) -> (StatusLog, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let log: StatusLog = Arc::default();
    let (mailbox, directory) = messaging();
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(mailbox);
    ports.directory = directory;
    let recorded = Arc::clone(&log);
    ports.status = Box::new(move |member, params| {
        recorded
            .lock()
            .unwrap()
            .push((member.to_owned(), params.clone()));
        match params.text.as_deref() {
            Some("storage") => Err("disk on fire at /secret/path".to_owned()),
            Some("refuse") => Ok(Err(ApiError::new(ErrorCode::TooLarge, "too long"))),
            text => Ok(Ok(StatusSetResult {
                status: text.map(str::to_owned),
                expires_at: text.map(|_| "2026-11-08T20:00:00.000Z".to_owned()),
            })),
        }
    });
    let shared = Arc::new(Shared::new(&test_info(), path, ports, launch_key()));
    let (stop, server) = start(path, &shared);
    (log, stop, server)
}

fn status_params(text: &str) -> StatusSetParams {
    StatusSetParams {
        text: Some(text.to_owned()),
        ttl_ms: None,
    }
}

#[test]
fn an_agent_sets_its_own_status_and_the_member_is_the_binding_not_the_call() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (log, stop, server) = status_server(&path);
    let mut ada = Client::bound_as(&path, "ada");
    let org_proto::Outcome::Result(value) = ada.call::<StatusSet>(&status_params("Drafting"))
    else {
        panic!("an agent sets its status")
    };
    assert_eq!(value["status"], "Drafting");
    // A `member` in the call is not read.
    let forged = ada.ask(|id| Request {
        id,
        method: "status.set".to_owned(),
        params: serde_json::json!({"text": "Hijack", "member": PAT_ID, "member_id": PAT_ID}),
        principal: None,
    });
    let _ = forged;
    let seen: Vec<String> = log.lock().unwrap().iter().map(|(m, _)| m.clone()).collect();
    assert!(
        !seen.is_empty() && seen.iter().all(|m| m == ADA_ID),
        "{seen:?}"
    );
    // A refusal keeps its code; a storage failure is a fixed text.
    assert_eq!(
        code_of(ada.call::<StatusSet>(&status_params("refuse"))),
        ErrorCode::TooLarge
    );
    let org_proto::Outcome::Error(error) = ada.call::<StatusSet>(&status_params("storage")) else {
        panic!("storage fails")
    };
    assert_eq!(error.code, ErrorCode::StorageError);
    assert!(!error.message.contains("secret"), "{}", error.message);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn only_an_agent_bound_connection_may_set_a_status_and_the_binding_is_checked_before_the_params() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (log, stop, server) = status_server(&path);
    let garbage = |client: &mut Client| {
        code_of(client.ask(|id| Request {
            id,
            method: "status.set".to_owned(),
            params: serde_json::json!({"text": ["not a string"]}),
            principal: None,
        }))
    };
    let mut client = Client::connect(&path);
    // Unbound: not_bound, whatever the params.
    assert_eq!(garbage(&mut client), ErrorCode::NotBound);
    assert_eq!(
        code_of(client.call::<StatusSet>(&status_params("x"))),
        ErrorCode::NotBound
    );
    // A person or the owner, bound through a grant: not_authorized.
    for who in ["pat", "owner"] {
        let mut person = Client::grant_bound(&path, who);
        assert_eq!(garbage(&mut person), ErrorCode::NotAuthorized, "{who}");
        assert_eq!(
            code_of(person.call::<StatusSet>(&status_params("x"))),
            ErrorCode::NotAuthorized,
            "{who}"
        );
    }
    // An agent with garbage params: invalid_request in fixed words.
    client.bind(Some("ada"), None);
    let org_proto::Outcome::Error(error) = client.ask(|id| Request {
        id,
        method: "status.set".to_owned(),
        params: serde_json::json!({"text": ["SECRET-STATUS"]}),
        principal: None,
    }) else {
        panic!("a refusal")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert!(!error.message.contains("SECRET"), "{}", error.message);
    assert!(log.lock().unwrap().is_empty(), "nothing reached the office");
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

// ---- live events on subscribe ----------------------------------------------------------

/// A server whose mailbox publishes to `live`, which subscribers read.
fn events_server(
    path: &Path,
    live: &Arc<LiveEvents>,
) -> (Arc<Mailbox>, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let (mailbox, directory) = messaging_with(Arc::clone(live));
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(Arc::clone(&mailbox));
    ports.directory = directory;
    ports.live = Arc::clone(live);
    let timing = Timing {
        idle: Duration::from_millis(20),
        ..Timing::default()
    };
    let shared = Arc::new(Shared::new(&test_info(), path, ports, launch_key()).with_timing(timing));
    let (stop, server) = start(path, &shared);
    (mailbox, stop, server)
}

/// The next event, skipping nothing: its name and data.
fn next_event(client: &mut Client) -> (String, serde_json::Value) {
    let message = client.next_message();
    (
        message["event"].as_str().expect("an event").to_owned(),
        message["data"].clone(),
    )
}

#[test]
fn an_app_subscriber_is_told_of_a_message_and_of_its_reading_after_it_subscribed() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let live = Arc::new(LiveEvents::new(Box::new(|| {})));
    let (_mailbox, stop, server) = events_server(&path, &live);
    let mut ada = Client::bound_as(&path, "ada");
    let mut remy = Client::bound_as(&path, "remy");
    // Sent BEFORE the app subscribed: never told.
    ada.call::<MsgSend>(&send_params(60, "remy", "earlier"));

    let mut app = Client::grant_bound(&path, OWNER_ID);
    assert!(matches!(app.subscribe(None), org_proto::Outcome::Result(_)));
    ada.call::<MsgSend>(&send_params(61, "remy", "now"));
    let (name, data) = next_event(&mut app);
    assert_eq!(name, "message.received");
    assert_eq!(data["header"]["id"], msg_id(61));
    assert_eq!(data["header"]["from_member_id"], ADA_ID);
    assert_eq!(data["header"]["to_member_id"], REMY_ID);
    assert!(
        !data.to_string().contains("now"),
        "no body in an event: {data}"
    );

    // Reading it is a state change.
    remy.call::<MsgRead>(&MsgReadParams {
        id: Some(msg_id(61)),
    });
    let (name, data) = next_event(&mut app);
    assert_eq!(name, "message.state_changed");
    assert_eq!(data["id"], msg_id(61));
    assert_eq!(data["state"], "read");
    assert!(
        app.nothing_within(Duration::from_millis(200)),
        "nothing else"
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_rebind_ends_the_live_events_too_and_a_new_subscriber_starts_from_now() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let live = Arc::new(LiveEvents::new(Box::new(|| {})));
    let (_mailbox, stop, server) = events_server(&path, &live);
    let mut ada = Client::bound_as(&path, "ada");
    let mut app = Client::grant_bound(&path, OWNER_ID);
    app.subscribe(None);
    // A bind ends the subscription: nothing more arrives on that connection.
    app.bind(Some("remy"), None);
    ada.call::<MsgSend>(&send_params(62, "remy", "missed"));
    assert!(app.nothing_within(Duration::from_millis(300)));
    let mut app = Client::grant_bound(&path, OWNER_ID);
    assert!(matches!(app.subscribe(None), org_proto::Outcome::Result(_)));
    assert!(
        app.nothing_within(Duration::from_millis(300)),
        "no replay of what was missed"
    );
    ada.call::<MsgSend>(&send_params(63, "remy", "seen"));
    let (name, data) = next_event(&mut app);
    assert_eq!(
        (name.as_str(), &data["header"]["id"]),
        ("message.received", &msg_id(63).into())
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

/// A server whose followers sleep `idle` between looks unless woken, over `feed`, with `live`
/// waking that feed on every publish (as the real office does).
fn waking_server(
    path: &Path,
    live: &Arc<LiveEvents>,
    feed: &Arc<FakeFeed>,
    timing: Timing,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let (mailbox, directory) = messaging_with(Arc::clone(live));
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(mailbox);
    ports.directory = directory;
    ports.live = Arc::clone(live);
    ports.feed = Some(Box::new(Arc::clone(feed)));
    let shared = Arc::new(Shared::new(&test_info(), path, ports, launch_key()).with_timing(timing));
    start(path, &shared)
}

#[test]
fn a_published_event_wakes_a_follower_that_would_otherwise_sleep_its_whole_idle_time() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let feed = Arc::new(FakeFeed::default());
    let live = {
        let feed = Arc::clone(&feed);
        Arc::new(LiveEvents::new(Box::new(move || feed.wake())))
    };
    let timing = Timing {
        idle: Duration::from_secs(5),
        ..Timing::default()
    };
    let (stop, server) = waking_server(&path, &live, &feed, timing);
    let mut ada = Client::bound_as(&path, "ada");
    let mut app = Client::grant_bound(&path, OWNER_ID);
    app.subscribe(None);
    // Let the follower go to sleep on its 5 s idle, then publish.
    std::thread::sleep(Duration::from_millis(300));
    let started = std::time::Instant::now();
    ada.call::<MsgSend>(&send_params(64, "remy", "wake"));
    let (name, _) = next_event(&mut app);
    assert_eq!(name, "message.received");
    // Without the wake it would sleep out the rest of its 5 s idle.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

fn presence(member: &str, status: &str) -> org_proto::directory::MemberPresenceChangedData {
    org_proto::directory::MemberPresenceChangedData {
        session_mode: None,
        external_session: None,
        member_id: member.to_owned(),
        presence: org_proto::directory::MemberPresence::Offline,
        last_seen_at: "2026-11-09T12:00:00.000Z".to_owned(),
        status: Some(status.to_owned()),
        status_expires_at: None,
        current_task_id: None,
    }
}

#[test]
fn presence_goes_at_once_then_at_most_once_a_gap_and_the_last_state_is_never_lost() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let feed = Arc::new(FakeFeed::default());
    let live = {
        let feed = Arc::clone(&feed);
        Arc::new(LiveEvents::new(Box::new(move || feed.wake())))
    };
    let gap = Duration::from_millis(600);
    let timing = Timing {
        idle: Duration::from_millis(20),
        presence_gap: gap,
        ..Timing::default()
    };
    let (stop, server) = waking_server(&path, &live, &feed, timing);
    let mut app = Client::grant_bound(&path, OWNER_ID);
    app.subscribe(None);

    let started = std::time::Instant::now();
    live.publish_presence(presence("A", "one"));
    let (name, first) = next_event(&mut app);
    assert_eq!(
        (name.as_str(), first["status"].as_str()),
        ("member.presence_changed", Some("one"))
    );
    assert!(started.elapsed() < gap / 2, "the first goes at once");

    // Inside A's gap: A's two updates coalesce to the latest and wait; B is not held.
    live.publish_presence(presence("A", "two"));
    live.publish_presence(presence("A", "three"));
    live.publish_presence(presence("B", "other"));
    let (_, second) = next_event(&mut app);
    let at_second = started.elapsed();
    let (_, third) = next_event(&mut app);
    let at_third = started.elapsed();
    assert_eq!(
        (second["member_id"].as_str(), second["status"].as_str()),
        (Some("B"), Some("other"))
    );
    assert!(at_second < gap / 2, "B goes at once: {at_second:?}");
    assert_eq!(
        (third["member_id"].as_str(), third["status"].as_str()),
        (Some("A"), Some("three"))
    );
    assert!(
        at_third >= gap,
        "A's held one waited out the gap: {at_third:?}"
    );
    assert!(
        app.nothing_within(Duration::from_millis(300)),
        "nothing else"
    );
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_subscriber_that_fell_more_than_a_ring_behind_is_disconnected_to_list_again() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use std::io::Read;
    let live = LiveEvents::new(Box::new(|| {}));
    for n in 0..crate::live::CAPACITY + 5 {
        live.publish_live(crate::live::Live::StateChanged(
            org_proto::msg::MessageStateChangedData {
                id: format!("M{n}"),
                thread_id: "T".into(),
                to_member_id: "X".into(),
                state: org_proto::msg::MessageLifecycleState::Read,
                triage_gen: 0,
                snoozed_until: None,
                snooze_after_task: false,
                reason: None,
                expired_waiting_person: false,
                updated_at: "2026-11-09T12:00:00.000Z".into(),
            },
        ));
    }
    // A pusher that starts before the first of them: the earliest are already gone.
    let (server_end, mut client_end) = UnixStream::pair().unwrap();
    client_end
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let out = Mutex::new(server_end);
    let generation = AtomicU64::new(0);
    let seq = AtomicU64::new(0);
    let wire = follow::Wire {
        out: &out,
        generation: &generation,
        mine: 0,
        seq: &seq,
        timing: Timing::default(),
    };
    let feed = Arc::new(FakeFeed::default());
    follow::push(
        &feed,
        &live,
        &wire,
        follow::Start {
            position: org_proto::org::Position { epoch: 1, seq: 1 },
            live: crate::live::Head {
                messages: 0,
                presence: 0,
            },
        },
    );
    // It returned, having sent nothing and closed the connection.
    let mut rest = Vec::new();
    assert_eq!(client_end.read_to_end(&mut rest).unwrap(), 0);
    assert_eq!(seq.load(Ordering::SeqCst), 0);
}

// ---- the watcher: a member that stops being bindable loses its held calls at once ------

/// A server for the watcher tests: the mailbox, the directory the test changes, the feed it
/// wakes, the live events, and how to stop it.
type UnbindServer = (
    Arc<Mailbox>,
    Arc<org_mailbox::testkit::InMemoryDirectory>,
    Arc<FakeFeed>,
    Arc<LiveEvents>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
);

/// A server whose followers and watcher sleep `idle` unless woken: the test changes the
/// directory under it, then wakes the feed as an organization change does.
fn unbind_server(path: &Path) -> UnbindServer {
    let feed = Arc::new(FakeFeed::default());
    let live = {
        let feed = Arc::clone(&feed);
        Arc::new(LiveEvents::new(Box::new(move || feed.wake())))
    };
    let (mailbox, directory) = messaging_with(Arc::clone(&live));
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(Arc::clone(&mailbox));
    ports.directory = directory.clone();
    ports.live = Arc::clone(&live);
    ports.feed = Some(Box::new(Arc::clone(&feed)));
    let timing = Timing {
        idle: Duration::from_secs(3),
        ..Timing::default()
    };
    let shared = Arc::new(Shared::new(&test_info(), path, ports, launch_key()).with_timing(timing));
    let (stop, server) = start(path, &shared);
    (mailbox, directory, feed, live, stop, server)
}

fn wait_params() -> MsgWaitParams {
    MsgWaitParams {
        timeout_ms: 30_000,
        from: None,
        urgent_only: false,
        after_seq: None,
    }
}

#[test]
fn a_held_wait_ends_not_bound_at_once_when_its_member_is_offboarded_made_office_run_or_removed() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::{members, POSITION};
    use org_proto::{AgentStatus, RunMode};
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, directory, feed, _live, stop, server) = unbind_server(&path);
    let ada = || members().into_iter().find(|m| m.id == ADA_ID).unwrap();
    for change in 0..3 {
        let mut idle_connection = Client::bound_as(&path, "ada");
        let held = idle_connection.call_later::<org_proto::msg::MsgWait>(&wait_params());
        // Another member's wait, which must stay.
        let mut remy = Client::bound_as(&path, "remy");
        remy.call_later::<org_proto::msg::MsgWait>(&wait_params());
        until("both waits are held", || mailbox.held_waits() >= 2);

        let mut changed = ada();
        match change {
            0 => changed.agent.as_mut().unwrap().status = AgentStatus::Offboarded,
            1 => changed.agent.as_mut().unwrap().run_mode = Some(RunMode::OnCall),
            _ => directory.remove(ADA_ID, POSITION),
        }
        if change < 2 {
            directory.upsert(changed, POSITION);
        }
        let started = std::time::Instant::now();
        // The organization changed: the idle connection sends nothing, and still hears.
        feed.push(11 + change as u64);
        let answer = idle_connection.answer();
        assert_eq!(answer.id, held, "change {change}");
        assert_eq!(
            code_of(answer.outcome),
            ErrorCode::NotBound,
            "change {change}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        // Remy's wait is still held.
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(mailbox.held_waits(), 1, "change {change}");
        drop(remy);
        until("remy's wait is gone with its connection", || {
            mailbox.held_waits() == 0
        });
        directory.upsert(ada(), POSITION);
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_connection_that_bound_as_someone_else_since_is_left_alone() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::{members, POSITION};
    use org_proto::AgentStatus;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (mailbox, directory, feed, _live, stop, server) = unbind_server(&path);
    let mut client = Client::bound_as(&path, "ada");
    // It acts as remy now; ada is no longer its member.
    client.bind(Some("remy"), None);
    client.call_later::<org_proto::msg::MsgWait>(&wait_params());
    until("remy's wait is held", || mailbox.held_waits() == 1);
    let mut ada = members().into_iter().find(|m| m.id == ADA_ID).unwrap();
    ada.agent.as_mut().unwrap().status = AgentStatus::Offboarded;
    directory.upsert(ada, POSITION);
    feed.push(12);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(mailbox.held_waits(), 1, "remy's wait was not touched");
    stop.store(true, Ordering::SeqCst);
    drop(client);
    server.join().unwrap();
}

#[test]
fn a_subscription_ends_when_its_person_stops_being_bindable() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::POSITION;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let (_mailbox, directory, feed, live, stop, server) = unbind_server(&path);
    let mut ada = Client::bound_as(&path, "ada");
    // pat, bound with the token, follows.
    let mut pat = Client::grant_bound(&path, "pat");
    assert!(matches!(pat.subscribe(None), org_proto::Outcome::Result(_)));
    ada.call::<MsgSend>(&send_params(70, "remy", "seen"));
    assert_eq!(next_event(&mut pat).0, "message.received");

    directory.remove(PAT_ID, POSITION);
    feed.push(13);
    std::thread::sleep(Duration::from_millis(300));
    // Whatever happens now is not pushed to pat.
    ada.call::<MsgSend>(&send_params(71, "remy", "unseen"));
    live.publish_presence(org_proto::directory::MemberPresenceChangedData {
        session_mode: None,
        external_session: None,
        member_id: "X".into(),
        presence: org_proto::directory::MemberPresence::Offline,
        last_seen_at: "2026-11-09T12:00:00.000Z".into(),
        status: None,
        status_expires_at: None,
        current_task_id: None,
    });
    // The organization change that removed pat may still be pushed to it (it was committed
    // before the subscription ended); nothing of what happened after is.
    while let Some(message) = pat.message_within(Duration::from_millis(500)) {
        assert_eq!(message["event"], "org.changed", "{message}");
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

/// A directory that can be made to fail, over the testkit's in-memory one.
struct FlakyDirectory {
    inner: Arc<org_mailbox::testkit::InMemoryDirectory>,
    failing: AtomicBool,
}

impl MemberDirectory for FlakyDirectory {
    fn resolve_member(
        &self,
        id_or_handle: &str,
    ) -> Result<Option<(org_proto::Member, org_proto::Position)>, org_mailbox::StoreError> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(org_mailbox::StoreError::new("the directory is down"));
        }
        self.inner.resolve_member(id_or_handle)
    }
}

#[test]
fn a_directory_failure_preserves_connections_but_restoring_a_revoked_member_does_not() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::POSITION;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let feed = Arc::new(FakeFeed::default());
    let live = {
        let feed = Arc::clone(&feed);
        Arc::new(LiveEvents::new(Box::new(move || feed.wake())))
    };
    let (mailbox, memory) = messaging_with(Arc::clone(&live));
    let flaky = Arc::new(FlakyDirectory {
        inner: Arc::clone(&memory),
        failing: AtomicBool::new(false),
    });
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(Arc::clone(&mailbox));
    ports.directory = flaky.clone();
    ports.live = Arc::clone(&live);
    ports.feed = Some(Box::new(Arc::clone(&feed)));
    let timing = Timing {
        idle: Duration::from_secs(3),
        ..Timing::default()
    };
    let shared = Arc::new(
        Shared::new(&test_info(), path.as_path(), ports, launch_key()).with_timing(timing),
    );
    let (stop, server) = start(&path, &shared);

    // The directory is down for a moment: nothing is ended.
    let mut pat = Client::grant_bound(&path, "pat");
    pat.subscribe(None);
    let mut ada = Client::bound_as(&path, "ada");
    let mut lookup_failure = Client::bound_as(&path, "remy");
    ada.call_later::<org_proto::msg::MsgWait>(&wait_params());
    until("a wait is held", || mailbox.held_waits() == 1);
    flaky.failing.store(true, Ordering::SeqCst);
    feed.push(21);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(mailbox.held_waits(), 1, "a failed lookup ends nothing");
    assert_eq!(
        code_of(lookup_failure.call::<org_proto::directory::Who>(&Default::default())),
        ErrorCode::NotBound
    );
    assert!(matches!(
        lookup_failure.call::<Hello>(&org_proto::HelloParams::default()),
        org_proto::Outcome::Result(_)
    ));

    // Once the watcher revokes pat, restoring the member cannot revive that connection.
    flaky.failing.store(false, Ordering::SeqCst);
    assert!(matches!(
        lookup_failure.bind(Some("remy"), None),
        org_proto::Outcome::Result(_)
    ));
    let pat_member = memory
        .resolve_member(PAT_ID)
        .unwrap()
        .map(|(member, _)| member)
        .unwrap();
    memory.remove(PAT_ID, POSITION);
    feed.push(22);
    until("pat is revoked or already closed", || {
        let bound = shared.bound.lock().unwrap();
        match bound.values().find(|(member, _)| member == PAT_ID) {
            Some((_, control)) => control.revoked.load(Ordering::SeqCst),
            None => true,
        }
    });
    memory.upsert(pat_member, POSITION);
    // Changes already on the wire may precede EOF, but the old connection must close.
    while let Some(message) = frame::read_message::<serde_json::Value>(&mut pat.reader).unwrap() {
        assert_eq!(message["event"], "org.changed");
    }
    assert!(
        shared
            .bound
            .lock()
            .unwrap()
            .values()
            .all(|(member, _)| member != PAT_ID),
        "the revoked connection must release its registration"
    );
    // The restored person can bind and subscribe on a fresh connection.
    let mut restored = Client::bound_as(&path, "pat");
    assert!(matches!(
        restored.subscribe(None),
        org_proto::Outcome::Result(_)
    ));
    stop.store(true, Ordering::SeqCst);
    drop((pat, ada));
    server.join().unwrap();
}

#[test]
fn a_pass_that_could_not_decide_is_repeated_on_a_quiet_log() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    use org_mailbox::testkit::fixture::POSITION;
    let dir = tempfile::Builder::new().prefix("sv").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let feed = Arc::new(FakeFeed::default());
    let live = {
        let feed = Arc::clone(&feed);
        Arc::new(LiveEvents::new(Box::new(move || feed.wake())))
    };
    let (mailbox, memory) = messaging_with(Arc::clone(&live));
    let flaky = Arc::new(FlakyDirectory {
        inner: Arc::clone(&memory),
        failing: AtomicBool::new(false),
    });
    let mut ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    ports.mailbox = Some(Arc::clone(&mailbox));
    ports.directory = flaky.clone();
    ports.live = Arc::clone(&live);
    ports.feed = Some(Box::new(Arc::clone(&feed)));
    // A short idle: the retry comes without any commit.
    let timing = Timing {
        idle: Duration::from_millis(100),
        ..Timing::default()
    };
    let shared = Arc::new(
        Shared::new(&test_info(), path.as_path(), ports, launch_key()).with_timing(timing),
    );
    let (stop, server) = start(&path, &shared);

    let mut ada = Client::bound_as(&path, "ada");
    let held = ada.call_later::<org_proto::msg::MsgWait>(&wait_params());
    until("a wait is held", || mailbox.held_waits() == 1);
    // Ada is removed in the same breath as the directory fails: the one pass for this commit
    // cannot decide.
    memory.remove(ADA_ID, POSITION);
    flaky.failing.store(true, Ordering::SeqCst);
    feed.push(31);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        mailbox.held_waits(),
        1,
        "nothing is ended while it cannot tell"
    );
    // The directory is back; no new commit. The watcher looks again by itself.
    flaky.failing.store(false, Ordering::SeqCst);
    let answer = ada.answer();
    assert_eq!(answer.id, held);
    assert_eq!(code_of(answer.outcome), ErrorCode::NotBound);
    stop.store(true, Ordering::SeqCst);
    drop(ada);
    server.join().unwrap();
}

/// `TASK-80.1` pass 2: the calls a connection answers before the dispatcher (`auth.whoami`, a
/// held `msg.wait`, `subscribe`) meet the Chief of Staff's gate too, and a failed read of her
/// delegation refuses rather than letting the call through.
#[test]
fn her_run_for_a_deactivated_member_gets_no_whoami_wait_or_subscription() {
    use super::delegation::tests::FakePort;
    use super::delegation::DELEGATION_DENIED;
    let _spawn = crate::transfer::tests::without_process_spawn();
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("d.sock");
    let active = org_office::CallerAuthority {
        active: true,
        is_person: true,
        is_owner: false,
        may_hire: false,
    };
    // The run bound as `ada` is the Chief of Staff's, acting for an active member at first.
    let port = Arc::new(FakePort::new(
        org_mailbox::testkit::fixture::ADA_ID,
        Delegation {
            caller_id: Some("member".into()),
            caller: active.clone(),
            dm_sender_id: None,
        },
    ));
    let mut office_ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    office_ports.delegation = Some(Arc::clone(&port) as Arc<dyn ChiefOfStaffPort>);
    let shared = Arc::new(Shared::new(&test_info(), &path, office_ports, launch_key()));
    let (stop, server) = start(&path, &shared);
    let mut stream = connect_bound(&path);
    let mut ask = |request: Request| {
        frame::write_message(&mut stream, &request).unwrap();
        frame::read_message::<Response>(&mut BufReader::new(&stream))
            .unwrap()
            .unwrap()
            .outcome
    };
    let whoami = |id| Request {
        id,
        method: "auth.whoami".into(),
        principal: None,
        params: serde_json::json!({}),
    };
    let wait = |id| {
        Request::new::<org_proto::msg::MsgWait>(
            id,
            &org_proto::msg::MsgWaitParams {
                timeout_ms: 1,
                from: None,
                urgent_only: false,
                after_seq: None,
            },
        )
        .unwrap()
    };
    let subscribe = |id| Request {
        id,
        method: "subscribe".into(),
        principal: None,
        params: serde_json::json!({}),
    };
    let denied = |outcome: &org_proto::Outcome| matches!(outcome, org_proto::Outcome::Error(e) if e.message == DELEGATION_DENIED);
    // Acting for an active member: `auth.whoami` and `subscribe` pass the gate (and are then
    // answered by their own rules); `msg.wait` is never hers.
    assert!(!denied(&ask(whoami(1))));
    assert!(!denied(&ask(subscribe(2))));
    assert!(denied(&ask(wait(3))));
    // The member is deactivated while the run lives: all three are refused at once.
    *port.current.lock().unwrap() = Delegation {
        caller_id: Some("member".into()),
        caller: org_office::CallerAuthority {
            active: false,
            ..active
        },
        dm_sender_id: None,
    };
    assert!(denied(&ask(whoami(4))));
    assert!(denied(&ask(wait(5))));
    assert!(denied(&ask(subscribe(6))));
    // The office cannot read her delegation: refused, never let through.
    port.broken.store(true, Ordering::SeqCst);
    for outcome in [ask(whoami(7)), ask(subscribe(8))] {
        assert!(
            matches!(outcome, org_proto::Outcome::Error(ref e) if e.code == ErrorCode::Unavailable),
            "{outcome:?}"
        );
    }
    drop(ask);
    stop.store(true, Ordering::SeqCst);
    drop(stream);
    server.join().unwrap();
}

struct CustomMockVerifier {
    managed_binding: org_office_sessions::ActiveRunBinding,
    mismatched_managed_binding: org_office_sessions::ActiveRunBinding,
    external_flagged_managed_binding: org_office_sessions::ActiveRunBinding,
    active: AtomicBool,
    external_active: AtomicBool,
    expected_managed_token: String,
    expected_external_token: String,
    mismatched_external_token: String,
    mismatched_managed_token: String,
    external_flagged_managed_token: String,
}

impl org_office_sessions::RunBindingVerifier for CustomMockVerifier {
    fn verify(
        &self,
        employee_id: &str,
        presented_token: Option<&str>,
        peer: &org_office_sessions::PeerIdentity,
    ) -> Result<org_office_sessions::ActiveRunBinding, org_office_sessions::BindingRejection> {
        assert_eq!(peer, &org_office_sessions::PeerIdentity::none());
        if employee_id != self.managed_binding.employee_id {
            return Err(org_office_sessions::BindingRejection::MemberMismatch);
        }
        match presented_token {
            None | Some("") => Err(org_office_sessions::BindingRejection::MissingToken),
            Some(tok) if tok == self.expected_managed_token => Ok(self.managed_binding.clone()),
            _ => Err(org_office_sessions::BindingRejection::UnknownToken),
        }
    }

    fn verify_binding(
        &self,
        employee_id: &str,
        presented_token: Option<&str>,
        peer: &org_office_sessions::PeerIdentity,
    ) -> Result<org_office_sessions::VerifiedRunBinding, org_office_sessions::BindingRejection>
    {
        use org_office_sessions::VerifiedRunBinding;
        match presented_token {
            Some(tok) if tok == self.expected_external_token => Ok(VerifiedRunBinding::External {
                employee_id: employee_id.to_owned(),
                session_id: "ext-sess-custom".into(),
            }),
            Some(tok) if tok == self.mismatched_external_token => {
                Ok(VerifiedRunBinding::External {
                    employee_id: "wrong-member-id".into(),
                    session_id: "ext-sess-wrong".into(),
                })
            }
            Some(tok) if tok == self.mismatched_managed_token => Ok(VerifiedRunBinding::Managed(
                self.mismatched_managed_binding.clone(),
            )),
            Some(tok) if tok == self.external_flagged_managed_token => Ok(
                VerifiedRunBinding::Managed(self.external_flagged_managed_binding.clone()),
            ),
            _ => self
                .verify(employee_id, presented_token, peer)
                .map(VerifiedRunBinding::Managed),
        }
    }

    fn has_active(&self, employee_id: &str) -> bool {
        employee_id == self.managed_binding.employee_id && self.active.load(Ordering::SeqCst)
    }

    fn has_active_external(&self, employee_id: &str, session_id: &str) -> bool {
        employee_id == self.managed_binding.employee_id
            && session_id == "ext-sess-custom"
            && self.external_active.load(Ordering::SeqCst)
    }
}

fn custom_verifier_fixture() -> (Arc<CustomMockVerifier>, Shared) {
    use org_office_sessions::{RunBindingRegistry, RunBindingVerifier};

    let reg = RunBindingRegistry::new();
    let issued = reg
        .issue(ADA_ID, "run-custom", "sess-custom", 0, None)
        .unwrap();
    let mismatched = reg
        .issue("wrong-member-id", "run-wrong", "sess-wrong", 0, None)
        .unwrap();
    let external_flagged = reg
        .issue_external(ADA_ID, "ext-misclassified", u64::MAX)
        .unwrap();
    assert!(external_flagged.is_external());

    let verifier = Arc::new(CustomMockVerifier {
        expected_managed_token: issued.expose_token().to_owned(),
        expected_external_token: "ext-tok-ok".into(),
        mismatched_external_token: "ext-tok-mismatch".into(),
        mismatched_managed_token: "managed-tok-mismatch".into(),
        external_flagged_managed_token: "managed-tok-external".into(),
        managed_binding: issued,
        mismatched_managed_binding: mismatched,
        external_flagged_managed_binding: external_flagged,
        active: AtomicBool::new(true),
        external_active: AtomicBool::new(true),
    });
    let mut office_ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    office_ports.run_binding_verifier = Some(Arc::clone(&verifier) as Arc<dyn RunBindingVerifier>);
    let shared = Shared::new(
        &test_info(),
        Path::new("/unused"),
        office_ports,
        launch_key(),
    );
    (verifier, shared)
}

fn bind_ada_request(id: u64, token: Option<&str>) -> Request {
    Request::new::<MsgBind>(
        id,
        &MsgBindParams {
            member: Some("ada".into()),
            session_token: token.map(str::to_owned),
            retired_token: None,
        },
    )
    .unwrap()
}

#[test]
fn custom_run_binding_verifier_binds_and_revokes_without_peer_pid() {
    use org_office_sessions::PeerIdentity;

    let (verifier, shared) = custom_verifier_fixture();
    let control = Control::default();
    let mut binding = Binding::Anonymous;

    // 1. Wrong token is refused and leaves connection anonymous.
    let refused = super::dispatch::answer_and_record(
        &bind_ada_request(1, Some("wrong-token")),
        &shared,
        &mut binding,
        &PeerIdentity::none(),
    );
    assert_eq!(code_of(refused.outcome), ErrorCode::NotAuthorized);
    assert_eq!(binding, Binding::Anonymous);

    // 2. Valid managed token binds cleanly even with PeerIdentity::none() (no kernel PID).
    let ok = super::dispatch::answer_and_record(
        &bind_ada_request(2, Some(&verifier.expected_managed_token)),
        &shared,
        &mut binding,
        &PeerIdentity::none(),
    );
    assert!(
        matches!(ok.outcome, org_proto::Outcome::Result(_)),
        "{ok:?}"
    );
    assert_eq!(binding.member(), Some(ADA_ID));
    assert!(matches!(
        super::binding::lookup_live_binding(&shared, &binding, &control),
        Some(super::binding::Lookup::Bindable(_))
    ));

    // 3. Once custom verifier reports managed inactive, lookup_live_binding immediately revokes.
    verifier.active.store(false, Ordering::SeqCst);
    assert!(matches!(
        super::binding::lookup_live_binding(&shared, &binding, &control),
        Some(super::binding::Lookup::Not)
    ));

    // 4. Custom verifier returning External binds as Verifier-backed Binding::External, stays live
    //    via `has_active_external` (even with `external_auth == None`), and revokes when inactive.
    let ext_ok = super::dispatch::answer_and_record(
        &bind_ada_request(3, Some("ext-tok-ok")),
        &shared,
        &mut binding,
        &PeerIdentity::none(),
    );
    assert!(
        matches!(ext_ok.outcome, org_proto::Outcome::Result(_)),
        "{ext_ok:?}"
    );
    assert_eq!(binding.external_session(), Some("ext-sess-custom"));
    assert!(matches!(
        super::binding::lookup_live_binding(&shared, &binding, &control),
        Some(super::binding::Lookup::Bindable(_))
    ));
    verifier.external_active.store(false, Ordering::SeqCst);
    assert!(matches!(
        super::binding::lookup_live_binding(&shared, &binding, &control),
        Some(super::binding::Lookup::Not)
    ));
}

#[test]
fn custom_run_binding_verifier_rejects_mismatched_or_external_managed_binding() {
    use org_office_sessions::PeerIdentity;

    let (_verifier, shared) = custom_verifier_fixture();
    for (id, token) in [
        (1, "managed-tok-mismatch"),
        (2, "managed-tok-external"),
        (3, "ext-tok-mismatch"),
    ] {
        let mut binding = Binding::Anonymous;
        let response = super::dispatch::answer_and_record(
            &bind_ada_request(id, Some(token)),
            &shared,
            &mut binding,
            &PeerIdentity::none(),
        );
        assert_eq!(
            code_of(response.outcome),
            ErrorCode::NotAuthorized,
            "token `{token}` must fail closed"
        );
        assert_eq!(binding, Binding::Anonymous);
    }
}

#[test]
fn github_connection_rpcs_refuse_agent_sessions_without_host_grant() {
    use org_proto::github::{
        AccountView, GitHubConnectionDisconnect, GitHubConnectionStart, GitHubConnectionState,
        GitHubConnectionStatus,
    };
    use org_proto::Call as _;

    let mut test_ports = ports(Box::new(|| Err(SnapshotFailure::Storage)));
    test_ports.github = Some(Box::new(|_member, request| {
        Some(
            Response::ok::<GitHubConnectionStatus>(
                request.id,
                &AccountView {
                    state: GitHubConnectionState::Disconnected,
                    login: None,
                    connected_at: None,
                    pending: None,
                    last_error: None,
                },
            )
            .unwrap(),
        )
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("office.sock");
    let shared = Shared::new(&test_info(), &path, test_ports, launch_key());

    for method in [
        GitHubConnectionStart::METHOD,
        GitHubConnectionStatus::METHOD,
        GitHubConnectionDisconnect::METHOD,
    ] {
        let req = Request {
            id: 1,
            method: method.into(),
            params: serde_json::json!({}),
            principal: None,
        };
        let mut agent_binding = Binding::Member {
            id: ADA_ID.into(),
            via_grant: false,
        };
        let refused = super::dispatch::answer(&req, &shared, &mut agent_binding);
        assert_eq!(
            code_of(refused.outcome),
            ErrorCode::NotAuthorized,
            "agent session without via_grant must be refused for {method}"
        );
    }

    let status_req = Request {
        id: 2,
        method: GitHubConnectionStatus::METHOD.into(),
        params: serde_json::json!({}),
        principal: None,
    };
    let mut person_grant_binding = Binding::Member {
        id: PAT_ID.into(),
        via_grant: true,
    };
    let ok = super::dispatch::answer(&status_req, &shared, &mut person_grant_binding);
    assert!(matches!(ok.outcome, org_proto::Outcome::Result(_)));
}
