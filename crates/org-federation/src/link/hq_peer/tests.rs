use std::time::{Duration, Instant};

use org_sync_proto::{write_sync_frame, write_sync_frame_if, SyncFrame};

use super::{write_sync_frame_before, FrameWrite};

#[test]
fn expired_session_frame_writes_nothing_and_a_live_frame_still_writes() {
    let mut wire = Vec::new();
    let expired = SyncFrame::SessionRpcRequest {
        request_id: "expired".into(),
        caller_member_id: "owner".into(),
        caller_is_owner: true,
        method: "member.session_start".into(),
        params_json: "{}".into(),
    };
    assert_eq!(
        write_sync_frame_before(&mut wire, &expired, Some(Instant::now())),
        FrameWrite::Expired
    );
    assert!(wire.is_empty());

    let live = SyncFrame::Pong { nonce: 42 };
    assert!(!write_sync_frame_if(&mut wire, &live, || false).unwrap());
    assert!(wire.is_empty());
    assert_eq!(
        write_sync_frame_before(
            &mut wire,
            &live,
            Some(Instant::now() + Duration::from_secs(60))
        ),
        FrameWrite::Sent
    );
    let mut expected = Vec::new();
    write_sync_frame(&mut expected, &live).unwrap();
    assert_eq!(wire, expected);
}

#[test]
fn a_live_session_frame_preserves_writer_failure() {
    struct BrokenWriter;

    impl std::io::Write for BrokenWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    assert_eq!(
        write_sync_frame_before(&mut BrokenWriter, &SyncFrame::Pong { nonce: 42 }, None),
        FrameWrite::Failed
    );
}
