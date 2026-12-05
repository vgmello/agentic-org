//! The satellite's persistent sync loop: reconnect backoff, bootstrap, outbox flushing, keepalive,
//! and activity waits.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::feed_wake::FeedWake;
use crate::link::{InboundDeliveryNotifier, SatelliteSyncSession, WakeRelayHandler};
use org_office::Office;
use org_sync_proto::SyncFrame;

use super::satellite_rpc::SatRpcContext;
use super::{
    SatSyncWake, IDLE_POLL_SLICE, KEEPALIVE_IDLE, KEEPALIVE_TIMEOUT, RECONNECT_MAX, RECONNECT_MIN,
};

/// Drains every buffered and socket-ready inbound frame of a persistent session, answering
/// relays, org events and session RPCs; the count handled, or why the session must end.
/// `federation_runtime` injects `federation::drain_satellite_inbound_persistent`, so this
/// stream never imports the federation module that drives it.
pub type DrainInbound = fn(
    &mut SatelliteSyncSession,
    Option<&WakeRelayHandler>,
    Option<&InboundDeliveryNotifier>,
    Option<&FeedWake>,
    &SatRpcContext<'_>,
) -> Result<usize, String>;

/// Runtime hooks passed into the satellite's persistent bidirectional mTLS loop.
pub struct PersistentSyncHooks {
    pub wake_handler: WakeRelayHandler,
    pub delivery_notifier: InboundDeliveryNotifier,
    pub feed_wake: Option<Arc<FeedWake>>,
    pub sessions: Weak<org_office_sessions::SessionManager>,
    pub drain_inbound: DrainInbound,
}

/// Runs the satellite's persistent bidirectional mTLS loop with instant local outbox flush,
/// instant HQ org/relay push handling, keepalive ping/pong, and exponential backoff reconnect.
pub fn run_persistent_satellite_sync(
    office: &Arc<Office>,
    stop: &Arc<AtomicBool>,
    sat_wake: &Arc<SatSyncWake>,
    hooks: &PersistentSyncHooks,
) {
    let mut backoff = RECONNECT_MIN;
    // One worker budget for every connection this loop makes: an RPC worker of a dropped
    // session keeps its slot until it finishes, so rapid reconnects can never run more than
    // `MAX_SATELLITE_RPC_WORKERS` at once (`TASK-174` AC #2).
    let rpc_workers = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        let mut session =
            match SatelliteSyncSession::connect_cancellable(Arc::clone(office), Some(stop)) {
                Ok(s) => {
                    backoff = RECONNECT_MIN;
                    // HQ is reachable again: wake the outbox shipper too (`TASK-98.6`).
                    sat_wake.notify();
                    s
                }
                Err(_) => {
                    let seen = sat_wake.generation();
                    let _ = sat_wake.wait_or_stop(seen, backoff, stop);
                    backoff = (backoff * 2).min(RECONNECT_MAX);
                    continue;
                }
            };
        if run_connected_session(&mut session, office, stop, sat_wake, hooks, &rpc_workers).is_err()
        {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let seen = sat_wake.generation();
            let _ = sat_wake.wait_or_stop(seen, backoff, stop);
            backoff = (backoff * 2).min(RECONNECT_MAX);
        }
    }
}

pub(crate) struct PersistentLoopState {
    last_wake_gen: u64,
    buffered_flush_until: Option<Instant>,
    last_rx: Instant,
    ping_sent_at: Option<Instant>,
    ping_nonce: u64,
    publication: PublicationRetry,
}

impl PersistentLoopState {
    /// A fresh connected session's state. The first loop pass counts as a wake, so it
    /// flushes and publishes at once.
    pub(crate) fn new(sat_wake: &SatSyncWake) -> Self {
        Self {
            last_wake_gen: sat_wake.generation().wrapping_sub(1),
            buffered_flush_until: None,
            last_rx: Instant::now(),
            ping_sent_at: None,
            ping_nonce: 1,
            publication: PublicationRetry::default(),
        }
    }
}

/// Retry pacing for local work publication. A publication failure is local: it never ends
/// the HQ session, so relays, RPCs and already queued work keep flowing while it backs off.
/// Any satellite wake (a local write, an RPC reply, a reconnect) retries at once; otherwise
/// the retry waits for its backoff, so a transient storage error delays work by about
/// `PUBLICATION_RETRY_MAX` at most.
#[derive(Default)]
struct PublicationRetry {
    retry_at: Option<Instant>,
    backoff: Duration,
    last_error: Option<String>,
}

const PUBLICATION_RETRY_MIN: Duration = Duration::from_secs(1);
const PUBLICATION_RETRY_MAX: Duration = Duration::from_secs(10);

impl PublicationRetry {
    fn due(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    fn backing_off(&self) -> bool {
        self.retry_at.is_some()
    }

    fn succeeded(&mut self) {
        if self.last_error.take().is_some() {
            eprintln!("agentic-org-office: satellite work publication recovered");
        }
        *self = Self::default();
    }

    fn failed(&mut self, error: String, now: Instant) {
        self.backoff = if self.backoff.is_zero() {
            PUBLICATION_RETRY_MIN
        } else {
            (self.backoff * 2).min(PUBLICATION_RETRY_MAX)
        };
        self.retry_at = Some(now + self.backoff);
        // Log a failure once, not on every retry.
        if self.last_error.as_deref() != Some(error.as_str()) {
            eprintln!(
                "agentic-org-office: {error}; retrying in {}s or on the next wake",
                self.backoff.as_secs()
            );
            self.last_error = Some(error);
        }
    }
}

fn bootstrap_connected_session(
    session: &mut SatelliteSyncSession,
    office: &Arc<Office>,
    hooks: &PersistentSyncHooks,
) -> Result<(), String> {
    if office
        .sync_status()
        .is_ok_and(|s| s.initial_snapshot_required)
    {
        let op_id = office.mint_id().to_string();
        session.sync_initial_snapshot(&op_id)?;
        if let Some(wake) = &hooks.feed_wake {
            wake.notify();
        }
        if let Some(sm) = hooks.sessions.upgrade() {
            let _ = sm.recover_on_startup();
        }
    }
    let applied = session.pull_org_events()?;
    if applied > 0 {
        if let Some(wake) = &hooks.feed_wake {
            wake.notify();
        }
    }
    Ok(())
}

/// One outbox pass of the persistent loop: publishes local work on a wake or when its retry
/// is due, then sends queued work and messages. Only transport and protocol failures end
/// the session.
pub(crate) fn flush_satellite_outboxes(
    session: &mut SatelliteSyncSession,
    office: &Office,
    sat_wake: &SatSyncWake,
    state: &mut PersistentLoopState,
) -> Result<(), String> {
    let cur_gen = sat_wake.generation();
    let wake_fired = cur_gen != state.last_wake_gen;
    if wake_fired {
        state.last_wake_gen = cur_gen;
    }
    if wake_fired || office.has_pending_journal_pipeline() {
        // A local write is waiting on the journal: confirm it now rather than after the
        // store's group-flush interval (`TASK-140`); this never blocks the loop.
        office.request_store_flush();
    }
    let now = Instant::now();
    if wake_fired || state.publication.due(now) {
        match session.publish_work_outbox() {
            Ok(_) => state.publication.succeeded(),
            Err(error) => state.publication.failed(error, now),
        }
    }
    // Transport and protocol failures still end the session.
    let flushed = session.send_work_outbox()? + session.flush_message_outbox()?;
    if flushed > 0 {
        state.buffered_flush_until = None;
        state.last_rx = Instant::now();
        state.ping_sent_at = None;
    } else if wake_fired || office.has_pending_journal_pipeline() {
        // Buffered `org-store` writes (e.g. `msg.reply`) return before the background
        // flusher confirms/materializes the entry a few milliseconds later; poll briefly at
        // 5 ms until the write clears the pipeline so RTT stays < 10 ms with 0% idle CPU.
        state.buffered_flush_until = Some(Instant::now() + Duration::from_millis(80));
    } else if state
        .buffered_flush_until
        .is_some_and(|until| Instant::now() >= until)
    {
        state.buffered_flush_until = None;
    }
    Ok(())
}

fn check_keepalive(
    session: &mut SatelliteSyncSession,
    state: &mut PersistentLoopState,
) -> Result<(), String> {
    if let Some(sent_at) = state.ping_sent_at {
        if sent_at.elapsed() >= KEEPALIVE_TIMEOUT {
            return Err("HQ keepalive ping timed out".into());
        }
    } else if state.last_rx.elapsed() >= KEEPALIVE_IDLE {
        state.ping_nonce = state.ping_nonce.wrapping_add(1);
        session.write_frame(&SyncFrame::Ping {
            nonce: state.ping_nonce,
        })?;
        state.ping_sent_at = Some(Instant::now());
    }
    Ok(())
}

fn has_immediate_satellite_work(
    sat_wake: &SatSyncWake,
    last_wake_gen: u64,
    replies: &Mutex<VecDeque<SyncFrame>>,
) -> bool {
    sat_wake.generation() != last_wake_gen
        || !replies.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
}

fn wait_for_satellite_activity(
    session: &SatelliteSyncSession,
    office: &Office,
    stop: &AtomicBool,
    sat_wake: &SatSyncWake,
    state: &PersistentLoopState,
) -> Result<(), String> {
    let wait = activity_wait(
        state,
        office.has_pending_journal_pipeline(),
        office.has_pending_replication_publication(),
    );
    if let Some(wake_fd) = sat_wake.read_fd() {
        match org_socket::poll_readable_either(session.raw_fd(), wake_fd, wait) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(format!("poll failed: {e}")),
        }
    } else {
        let _ = sat_wake.wait_or_stop(
            state.last_wake_gen,
            wait.min(Duration::from_millis(50)),
            stop,
        );
        Ok(())
    }
}

/// How long the loop may wait for activity: 5 ms while a write settles or publication is
/// behind its durable watermark, else the idle slice. Publication that is backing off after
/// a failure waits for a wake or the idle slice, not 5 ms.
fn activity_wait(
    state: &PersistentLoopState,
    journal_pending: bool,
    publication_pending: bool,
) -> Duration {
    if state.buffered_flush_until.is_some()
        || journal_pending
        || (publication_pending && !state.publication.backing_off())
    {
        Duration::from_millis(5)
    } else {
        IDLE_POLL_SLICE
    }
}

fn run_connected_session(
    session: &mut SatelliteSyncSession,
    office: &Arc<Office>,
    stop: &Arc<AtomicBool>,
    sat_wake: &Arc<SatSyncWake>,
    hooks: &PersistentSyncHooks,
    rpc_workers: &Arc<AtomicUsize>,
) -> Result<(), String> {
    bootstrap_connected_session(session, office, hooks)?;
    let replies: Arc<Mutex<VecDeque<SyncFrame>>> = Arc::default();
    let mut state = PersistentLoopState::new(sat_wake);

    while !stop.load(Ordering::SeqCst) {
        flush_satellite_outboxes(session, office, sat_wake, &mut state)?;
        flush_rpc_replies(session, &replies)?;
        let rpc_ctx = SatRpcContext {
            sessions: &hooks.sessions,
            replies: &replies,
            sat_wake,
            active_workers: rpc_workers,
        };
        let drained = (hooks.drain_inbound)(
            session,
            Some(&hooks.wake_handler),
            Some(&hooks.delivery_notifier),
            hooks.feed_wake.as_deref(),
            &rpc_ctx,
        )?;
        if drained > 0 {
            state.last_rx = Instant::now();
            state.ping_sent_at = None;
        }
        flush_rpc_replies(session, &replies)?;
        if has_immediate_satellite_work(sat_wake, state.last_wake_gen, &replies) {
            continue;
        }
        check_keepalive(session, &mut state)?;
        sat_wake.drain_pipe();
        if has_immediate_satellite_work(sat_wake, state.last_wake_gen, &replies) {
            continue;
        }
        wait_for_satellite_activity(session, office, stop, sat_wake, &state)?;
    }
    Ok(())
}

fn flush_rpc_replies(
    session: &mut SatelliteSyncSession,
    replies: &Arc<Mutex<VecDeque<SyncFrame>>>,
) -> Result<(), String> {
    loop {
        let next = replies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front();
        let Some(frame) = next else {
            return Ok(());
        };
        session.write_frame(&frame)?;
    }
}

#[cfg(test)]
#[path = "persistent_tests.rs"]
mod tests;
