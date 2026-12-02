use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use org_proto::attachments::{
    AttachmentUploadBeginParams, AttachmentUploadChunkParams, AttachmentUploadRef,
};
use org_store::{Clock, Timestamp};

use super::*;
use crate::{office::testkit, organization::testkit::CREATION_AT};

const REPLAY_THREAD: &str = "attachment-replay";

struct PauseReplay {
    pause: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl PauseReplay {
    fn wait_on_replay_thread(&self) {
        if thread::current().name() == Some(REPLAY_THREAD) {
            let pause = self.pause.lock().unwrap().take();
            if let Some((reached, resume)) = pause {
                reached.send(()).unwrap();
                resume.recv().unwrap();
            }
        }
    }
}

impl Clock for PauseReplay {
    fn now(&self) -> Timestamp {
        self.wait_on_replay_thread();
        CREATION_AT
    }
}

#[derive(Clone, Copy)]
enum PauseAt {
    StageLookup,
    KeptBytes,
}

fn committed_upload(office: &Office, owner: &str) -> String {
    let bytes = b"name,score\nAda,10\n";
    let begun = office
        .attachment_upload_begin(
            owner,
            AttachmentUploadBeginParams {
                filename: "scores.csv".into(),
                mime_type: "text/csv".into(),
                byte_count: bytes.len() as u64,
            },
        )
        .unwrap()
        .unwrap();
    let upload_id = begun.upload.upload_id;
    office
        .attachment_upload_chunk(
            owner,
            AttachmentUploadChunkParams {
                upload_id: upload_id.clone(),
                offset: 0,
                data_base64: STANDARD.encode(bytes),
            },
        )
        .unwrap()
        .unwrap();
    office
        .attachment_upload_commit(
            owner,
            AttachmentUploadRef {
                upload_id: upload_id.clone(),
            },
        )
        .unwrap()
        .unwrap();
    upload_id
}

fn attach_params(
    office: &Office,
    kind: AttachmentTargetKind,
    upload: String,
) -> AttachmentAttachParams {
    AttachmentAttachParams {
        command_id: office.mint_id().to_string(),
        upload_id: Some(upload),
        source_attachment_id: None,
        target_kind: kind,
        target_id: None,
        title: None,
        description: None,
        artifact_status: None,
    }
}

fn attachment_replay_race(
    kind: AttachmentTargetKind,
    pause_at: PauseAt,
    another_caller: bool,
    new_title: Option<&str>,
) -> (AttachmentResult, Result<AttachmentResult, ApiError>) {
    let mut office = Office::for_test(testkit::TestOffice::default());
    let binding = testkit::request().1;
    let owner = binding.owner_member_id;
    let replay_actor = if another_caller {
        binding.bootstrap.hr_employee_id
    } else {
        owner.clone()
    };
    let upload = committed_upload(&office, &owner);
    let params = attach_params(&office, kind, upload.clone());
    let mut replay_params = params.clone();
    replay_params.title = new_title.map(str::to_owned);

    let (reached, paused) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let pause = PauseReplay {
        pause: Mutex::new(Some((reached, wait))),
    };
    match pause_at {
        // staged_for reads the clock after the initial receipt miss, before peeking.
        PauseAt::StageLookup => office.clock = Arc::new(pause),
        // staged_for checks acting-for after peeking and authorizing the upload.
        PauseAt::KeptBytes => office.set_attachment_acting_for(Box::new(move |_| {
            pause.wait_on_replay_thread();
            None
        })),
    }
    let office = &office;
    thread::scope(move |scope| {
        let replay = thread::Builder::new()
            .name(REPLAY_THREAD.into())
            .spawn_scoped(scope, move || {
                office.attachment_attach(&replay_actor, replay_params)
            })
            .unwrap();
        paused.recv_timeout(Duration::from_secs(10)).unwrap();
        let original = office.attachment_attach(&owner, params).unwrap().unwrap();
        assert!(office
            .attachments
            .staging
            .peek(&upload, CREATION_AT.0)
            .unwrap()
            .is_none());
        resume.send(()).unwrap();
        (original, replay.join().unwrap().unwrap())
    })
}

#[test]
fn attachment_replay_returns_the_receipt_committed_during_its_stage_lookup() {
    for kind in [
        AttachmentTargetKind::Organization,
        AttachmentTargetKind::UserPrivate,
    ] {
        let (original, replay) = attachment_replay_race(kind, PauseAt::StageLookup, false, None);
        assert_eq!(replay.unwrap(), original);
    }
}

#[test]
fn attachment_replay_rechecks_request_and_caller_after_the_stage_disappears() {
    for kind in [
        AttachmentTargetKind::Organization,
        AttachmentTargetKind::UserPrivate,
    ] {
        let (_, replay) =
            attachment_replay_race(kind, PauseAt::StageLookup, false, Some("Different title"));
        assert_eq!(replay.unwrap_err().code, ErrorCode::OperationReused);

        let (_, replay) = attachment_replay_race(kind, PauseAt::StageLookup, true, None);
        let expected = if kind == AttachmentTargetKind::UserPrivate {
            ErrorCode::NotFound
        } else {
            ErrorCode::OperationReused
        };
        assert_eq!(replay.unwrap_err().code, expected);
    }
}

#[test]
fn attachment_replay_returns_not_found_without_a_stage_or_receipt() {
    let office = Office::for_test(testkit::TestOffice::default());
    let owner = testkit::request().1.owner_member_id;
    let params = attach_params(
        &office,
        AttachmentTargetKind::UserPrivate,
        office.mint_id().to_string(),
    );
    let result = office.attachment_attach(&owner, params).unwrap();
    assert_eq!(result.unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn attachment_replay_returns_the_receipt_when_kept_bytes_disappear_after_lookup() {
    for kind in [
        AttachmentTargetKind::Organization,
        AttachmentTargetKind::UserPrivate,
    ] {
        let (original, replay) = attachment_replay_race(kind, PauseAt::KeptBytes, false, None);
        assert_eq!(replay.unwrap(), original);

        let (_, replay) =
            attachment_replay_race(kind, PauseAt::KeptBytes, false, Some("Different title"));
        assert_eq!(replay.unwrap_err().code, ErrorCode::OperationReused);
    }
}

#[test]
fn attachment_replay_preserves_kept_file_storage_errors_without_a_receipt() {
    use std::{fs, io};

    let office = Office::for_test(testkit::TestOffice::default());
    let owner = testkit::request().1.owner_member_id;
    let upload = committed_upload(&office, &owner);
    let params = attach_params(&office, AttachmentTargetKind::UserPrivate, upload.clone());
    let kept = office.attachments.staging.root().join(upload).join("kept");
    fs::remove_file(&kept).unwrap();

    let assert_storage_kind = |expected| {
        let err = office
            .attachment_attach(&owner, params.clone())
            .unwrap_err();
        let OfficeError::Storage(cause) = err else {
            panic!("expected a storage error, got {err:?}");
        };
        assert_eq!(cause.downcast_ref::<io::Error>().unwrap().kind(), expected);
    };
    assert_storage_kind(io::ErrorKind::NotFound);
    fs::create_dir(kept).unwrap();
    assert_storage_kind(io::ErrorKind::InvalidInput);
}
