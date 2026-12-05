//! An upload HQ holds in memory ends on its own (`TASK-98.6`): quiet for its idle limit, or
//! running past [`UPLOAD_TOTAL_MAX`] however steadily it trickles in, and its room in the
//! budget comes back either way. One satellite holds at most one upload at a time.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use org_office::attachments::blobs::ContentHash;
use org_office::attachments::records::{self, AttachmentRecord};
use org_office::{Office, TestOffice};
use org_proto::attachments::AttachmentTargetKind;
use org_store::Id;
use org_sync_proto::{BlobAssembler, OfficeId, OrgId, SyncFrame};

use super::{
    commit_and_ack_with, handle_chunk_with, BudgetHold, Chunk, HqBlobUpload, Reply,
    MAX_HQ_BLOB_BYTES_IN_FLIGHT, UPLOAD_IDLE, UPLOAD_TOTAL_MAX,
};
use crate::link::hq_peer::HqSessionPeer;
use crate::stream::HqPeerRegistry;

const SAT_A: &str = "0195a000-0000-7000-8000-00000000b10a";
const SAT_B: &str = "0195a000-0000-7000-8000-00000000b10b";
const BYTES: &[u8] = b"held in HQ's memory";

/// An upload of satellite `sat` that started `started_ago` and last heard `quiet_for` ago.
fn upload(
    office: &Office,
    peers: &Arc<HqPeerRegistry>,
    sat: &str,
    started_ago: Duration,
    quiet_for: Duration,
) -> HqBlobUpload {
    let record = AttachmentRecord {
        id: office.mint_id(),
        target_kind: AttachmentTargetKind::Organization,
        target_id: None,
        content_sha256: ContentHash::of(BYTES),
        mime_type: "text/plain".into(),
        byte_count: BYTES.len() as u64,
        filename: "held.txt".into(),
        title: "Held".into(),
        description: None,
        artifact_status: Default::default(),
        width: None,
        height: None,
        page_count: None,
        uploaded_by_employee_id: Id::parse(office.owner_member_id()).unwrap(),
        created_at: "2026-11-26T10:00:00.000Z".into(),
        updated_at: "2026-11-26T10:00:00.000Z".into(),
    };
    let shipped = office
        .attachment_ingest_check(
            sat,
            record.id.as_str(),
            record.content_sha256.as_str(),
            record.byte_count,
            &records::encode(&record),
        )
        .unwrap()
        .unwrap();
    assert!(peers.try_reserve_blob_bytes(sat, record.byte_count, MAX_HQ_BLOB_BYTES_IN_FLIGHT));
    let now = Instant::now();
    let ago = |d: Duration| now.checked_sub(d).expect("the clock has run long enough");
    HqBlobUpload {
        request_id: "upload".into(),
        assembler: BlobAssembler::new(
            record.content_sha256.as_str(),
            record.byte_count,
            shipped.max_bytes(),
        )
        .unwrap(),
        shipped,
        started_at: ago(started_ago),
        last_chunk: ago(quiet_for),
        idle: UPLOAD_IDLE,
        hold: BudgetHold {
            peers: Arc::clone(peers),
            sat_id: sat.to_owned(),
        },
    }
}

#[test]
fn a_quiet_or_endless_upload_expires_and_returns_its_budget() {
    let office = Office::for_test(TestOffice::default());
    let peers = Arc::new(HqPeerRegistry::default());
    let held = BYTES.len() as u64;

    let mut fresh = Some(upload(
        &office,
        &peers,
        SAT_A,
        Duration::ZERO,
        Duration::ZERO,
    ));
    HqBlobUpload::expire_if_idle(&mut fresh);
    assert!(fresh.is_some(), "a live upload stays");
    assert_eq!(peers.blob_bytes_in_flight(), held);
    drop(fresh);
    assert_eq!(peers.blob_bytes_in_flight(), 0);

    // No chunk for the idle limit: dropped, room returned.
    let mut quiet = Some(upload(
        &office,
        &peers,
        SAT_A,
        UPLOAD_IDLE,
        UPLOAD_IDLE + Duration::from_secs(1),
    ));
    assert_eq!(peers.blob_bytes_in_flight(), held);
    HqBlobUpload::expire_if_idle(&mut quiet);
    assert!(quiet.is_none());
    assert_eq!(peers.blob_bytes_in_flight(), 0);

    // A chunk a moment ago, but running past the total limit: a trickle is dropped too.
    let mut trickle = Some(upload(
        &office,
        &peers,
        SAT_A,
        UPLOAD_TOTAL_MAX + Duration::from_secs(1),
        Duration::from_secs(1),
    ));
    HqBlobUpload::expire_if_idle(&mut trickle);
    assert!(trickle.is_none());
    assert_eq!(peers.blob_bytes_in_flight(), 0);
    let mut empty: Option<HqBlobUpload> = None;
    HqBlobUpload::expire_if_idle(&mut empty);
    assert!(empty.is_none());
}

#[test]
fn one_satellite_holds_at_most_one_upload_at_a_time_within_the_server_budget() {
    let office = Office::for_test(TestOffice::default());
    let peers = Arc::new(HqPeerRegistry::default());
    let first = upload(&office, &peers, SAT_A, Duration::ZERO, Duration::ZERO);
    // A second upload of the same satellite (on any session) waits for the first.
    assert!(!peers.try_reserve_blob_bytes(SAT_A, 1, MAX_HQ_BLOB_BYTES_IN_FLIGHT));
    // Another satellite still gets room, but never past the server's total.
    assert!(!peers.try_reserve_blob_bytes(
        SAT_B,
        MAX_HQ_BLOB_BYTES_IN_FLIGHT,
        MAX_HQ_BLOB_BYTES_IN_FLIGHT
    ));
    let second = upload(&office, &peers, SAT_B, Duration::ZERO, Duration::ZERO);
    assert_eq!(peers.blob_bytes_in_flight(), 2 * BYTES.len() as u64);
    drop(first);
    assert_eq!(peers.blob_bytes_in_flight(), BYTES.len() as u64);
    assert!(peers.try_reserve_blob_bytes(SAT_A, 1, MAX_HQ_BLOB_BYTES_IN_FLIGHT));
    peers.release_blob_bytes(SAT_A);
    drop(second);
    assert_eq!(peers.blob_bytes_in_flight(), 0);
    // A release for a satellite holding nothing changes nothing.
    peers.release_blob_bytes(SAT_B);
    assert_eq!(peers.blob_bytes_in_flight(), 0);
}

#[test]
fn completed_upload_releases_budget_before_sending_ack() {
    let office = Office::for_test(TestOffice::default());
    let peers = Arc::new(HqPeerRegistry::default());
    let org_id = OrgId::new(&office.info().org_id).unwrap();
    let sat_id = OfficeId::new(SAT_A).unwrap();
    let stop = AtomicBool::new(false);
    let peer = HqSessionPeer {
        office: &office,
        org_id: &org_id,
        sat_id: &sat_id,
        cert_serial_hex: "01",
        session_stop: &stop,
        server_stop: &stop,
    };

    let active = upload(&office, &peers, SAT_A, Duration::ZERO, Duration::ZERO);
    let attachment_id = active.shipped.attachment_id();
    let digest = ContentHash::of(BYTES).to_string();
    let mut slot = Some(active);
    let held = BYTES.len() as u64;
    let split = 5usize;

    // Partial chunk keeps the reservation alive and writes no reply.
    let first_b64 = STANDARD.encode(&BYTES[..split]);
    let mut wrote_partial = false;
    assert!(handle_chunk_with(
        &peer,
        &peers,
        &mut slot,
        "upload",
        Chunk {
            content_sha256: &digest,
            offset: 0,
            total_bytes: held,
            data_b64: &first_b64,
        },
        |_| {
            wrote_partial = true;
            true
        },
    ));
    assert!(!wrote_partial);
    assert!(slot.is_some());
    assert_eq!(peers.blob_bytes_in_flight(), held);

    // Final chunk commits the blob and releases the reservation strictly before writing BlobAck.
    let rest_b64 = STANDARD.encode(&BYTES[split..]);
    let mut ack_observed = false;
    assert!(handle_chunk_with(
        &peer,
        &peers,
        &mut slot,
        "upload",
        Chunk {
            content_sha256: &digest,
            offset: split as u64,
            total_bytes: held,
            data_b64: &rest_b64,
        },
        |frame| {
            ack_observed = true;
            assert!(
                matches!(frame, SyncFrame::BlobAck { accepted: true, .. }),
                "{frame:?}"
            );
            assert_eq!(
                peers.blob_bytes_in_flight(),
                0,
                "upload reservation must be released before accepted BlobAck is written"
            );
            assert!(
                peers.try_reserve_blob_bytes(SAT_A, 1, MAX_HQ_BLOB_BYTES_IN_FLIGHT),
                "satellite upload slot must be free before accepted BlobAck is written"
            );
            peers.release_blob_bytes(SAT_A);
            assert!(
                office
                    .attachment_peer_fetch(&attachment_id)
                    .unwrap()
                    .is_ok(),
                "blob must be committed before reservation release and ACK"
            );
            true
        },
    ));
    assert!(ack_observed);
    assert!(slot.is_none());
    assert_eq!(peers.blob_bytes_in_flight(), 0);
}

#[test]
fn refused_commit_and_bad_chunk_release_budget_before_sending_refusal_ack() {
    let office = Office::for_test(TestOffice::default());
    let peers = Arc::new(HqPeerRegistry::default());
    let org_id = OrgId::new(&office.info().org_id).unwrap();
    let sat_id = OfficeId::new(SAT_A).unwrap();
    let stop = AtomicBool::new(false);
    let peer = HqSessionPeer {
        office: &office,
        org_id: &org_id,
        sat_id: &sat_id,
        cert_serial_hex: "01",
        session_stop: &stop,
        server_stop: &stop,
    };

    // Refused commit path: mismatched bytes trigger refusal after ingest check, releasing budget first.
    let active = upload(&office, &peers, SAT_A, Duration::ZERO, Duration::ZERO);
    let attachment_id = active.shipped.attachment_id();
    let digest = ContentHash::of(BYTES).to_string();
    let reply = Reply {
        request_id: "refused-commit",
        attachment_id: &attachment_id,
        content_sha256: &digest,
    };
    let mut refused_commit_observed = false;
    assert!(commit_and_ack_with(
        &peer,
        &peers,
        &reply,
        &active.shipped,
        Some(b"wrong bytes".to_vec()),
        Some(active.hold),
        |frame| {
            refused_commit_observed = true;
            assert!(
                matches!(
                    frame,
                    SyncFrame::BlobAck {
                        accepted: false,
                        ..
                    }
                ),
                "{frame:?}"
            );
            assert_eq!(
                peers.blob_bytes_in_flight(),
                0,
                "upload reservation must be released before refusal BlobAck is written"
            );
            true
        },
    ));
    assert!(refused_commit_observed);

    // Invalid chunk path also releases the reservation before sending refusal.
    let mut slot = Some(upload(
        &office,
        &peers,
        SAT_A,
        Duration::ZERO,
        Duration::ZERO,
    ));
    let mut bad_chunk_observed = false;
    assert!(handle_chunk_with(
        &peer,
        &peers,
        &mut slot,
        "upload",
        Chunk {
            content_sha256: &digest,
            offset: 1,
            total_bytes: BYTES.len() as u64,
            data_b64: &STANDARD.encode(BYTES),
        },
        |frame| {
            bad_chunk_observed = true;
            assert!(
                matches!(
                    frame,
                    SyncFrame::BlobAck {
                        accepted: false,
                        code: Some(ref code),
                        ..
                    } if code == "invalid_request"
                ),
                "{frame:?}"
            );
            assert_eq!(peers.blob_bytes_in_flight(), 0);
            true
        },
    ));
    assert!(bad_chunk_observed);
    assert!(slot.is_none());

    // Already-present accepted commit (`hold = None`) must not disturb an active reservation for
    // the same satellite on another session.
    let seed = upload(&office, &peers, SAT_A, Duration::ZERO, Duration::ZERO);
    let seed_id = seed.shipped.attachment_id();
    let seed_reply = Reply {
        request_id: "seed",
        attachment_id: &seed_id,
        content_sha256: &digest,
    };
    assert!(commit_and_ack_with(
        &peer,
        &peers,
        &seed_reply,
        &seed.shipped,
        Some(BYTES.to_vec()),
        Some(seed.hold),
        |frame| matches!(frame, SyncFrame::BlobAck { accepted: true, .. }),
    ));
    assert_eq!(peers.blob_bytes_in_flight(), 0);

    let other_hold = upload(&office, &peers, SAT_A, Duration::ZERO, Duration::ZERO);
    let expected = BYTES.len() as u64;
    let present_reply = Reply {
        request_id: "already-present",
        attachment_id: &seed_id,
        content_sha256: &digest,
    };
    let mut present_ack_observed = false;
    assert!(commit_and_ack_with(
        &peer,
        &peers,
        &present_reply,
        &seed.shipped,
        None,
        None,
        |frame| {
            present_ack_observed = true;
            assert!(
                matches!(frame, SyncFrame::BlobAck { accepted: true, .. }),
                "{frame:?}"
            );
            assert_eq!(peers.blob_bytes_in_flight(), expected);
            true
        },
    ));
    assert!(present_ack_observed);
    drop(other_hold);
    assert_eq!(peers.blob_bytes_in_flight(), 0);
}
