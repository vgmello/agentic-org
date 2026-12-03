use std::time::{Duration, Instant};

use super::{
    activity_wait, PersistentLoopState, PublicationRetry, SatSyncWake, IDLE_POLL_SLICE,
    PUBLICATION_RETRY_MAX, PUBLICATION_RETRY_MIN,
};

const FAST: Duration = Duration::from_millis(5);

#[test]
fn a_failed_publication_backs_off_exponentially_up_to_the_cap() {
    let mut retry = PublicationRetry::default();
    let start = Instant::now();
    assert!(retry.due(start));
    assert!(!retry.backing_off());

    retry.failed("boom".into(), start);
    assert!(retry.backing_off());
    assert!(!retry.due(start));
    assert!(retry.due(start + PUBLICATION_RETRY_MIN));

    let mut expected = PUBLICATION_RETRY_MIN;
    for _ in 0..10 {
        retry.failed("boom".into(), start);
        expected = (expected * 2).min(PUBLICATION_RETRY_MAX);
        assert_eq!(retry.backoff, expected);
    }
    assert_eq!(retry.backoff, PUBLICATION_RETRY_MAX);
    assert!(!retry.due(start + PUBLICATION_RETRY_MAX - Duration::from_millis(1)));
    assert!(retry.due(start + PUBLICATION_RETRY_MAX));
}

#[test]
fn a_successful_publication_resets_the_backoff() {
    let mut retry = PublicationRetry::default();
    let now = Instant::now();
    retry.failed("boom".into(), now);
    retry.failed("boom".into(), now);
    retry.succeeded();
    assert!(!retry.backing_off());
    assert!(retry.due(now));
    assert!(retry.last_error.is_none());
    retry.failed("again".into(), now);
    assert_eq!(retry.backoff, PUBLICATION_RETRY_MIN);
}

#[test]
fn the_loop_polls_fast_only_while_a_write_settles_or_publication_is_due() {
    let wake = SatSyncWake::default();
    let mut state = PersistentLoopState::new(&wake);
    assert_eq!(activity_wait(&state, false, false), IDLE_POLL_SLICE);
    assert_eq!(activity_wait(&state, true, false), FAST);
    assert_eq!(activity_wait(&state, false, true), FAST);
    state.buffered_flush_until = Some(Instant::now());
    assert_eq!(activity_wait(&state, false, false), FAST);
}

#[test]
fn publication_backing_off_after_a_failure_waits_for_the_idle_slice() {
    let wake = SatSyncWake::default();
    let mut state = PersistentLoopState::new(&wake);
    state.publication.failed("boom".into(), Instant::now());
    assert_eq!(activity_wait(&state, false, true), IDLE_POLL_SLICE);
    // A settling write still polls fast while publication backs off.
    assert_eq!(activity_wait(&state, true, true), FAST);
    state.publication.succeeded();
    assert_eq!(activity_wait(&state, false, true), FAST);
}
