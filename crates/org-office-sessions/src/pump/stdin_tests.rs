//! Runtime stdin delivery through the real pump and a real child (`TASK-333.88`): a line larger
//! than the pipe buffer reaches a slow reader intact, and nothing is marked delivered before it.

use std::ffi::OsString;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use org_agent_runtime::{
    encode_line, Control, ControlError, ExitInfo, Output, Session, SessionEvent,
};
use org_supervise::{Environment, PreparedSpawn, SearchPath, SessionMark, SpawnSpec, Spawned};

use super::tests::test_pump_ctx;
use super::{queue_turn_with_attachments, run_pump, QueuedTurn};

const LINE_TEXT_BYTES: usize = 1024 * 1024;

/// Ready at start; each turn writes its text as one JSON line, then reports it delivered.
struct OneLineSession;

struct RejectSendSession;

impl Session for OneLineSession {
    fn start(&mut self, _now: Instant) -> Vec<Output> {
        vec![Output::Event(SessionEvent::Ready {
            runtime_version: None,
            pid: None,
            agents: Vec::new(),
            permission_mode: None,
        })]
    }
    fn on_line(&mut self, _line: &[u8], _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_truncated(&mut self, _len: usize, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_stderr_line(&mut self, _line: &[u8], _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_stdout_closed(&mut self, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_exit(&mut self, _exit: ExitInfo, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_tick(&mut self, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn control(&mut self, cmd: Control, _now: Instant) -> Result<Vec<Output>, ControlError> {
        let Control::Send { text, .. } = cmd else {
            return Ok(Vec::new());
        };
        let line = encode_line(&serde_json::json!({ "text": text })).unwrap();
        Ok(vec![
            Output::Write(line),
            Output::Event(SessionEvent::MidTurnDelivered {
                delivery_id: "d-big".into(),
            }),
        ])
    }
    fn next_deadline(&self) -> Option<Instant> {
        None
    }
}

impl Session for RejectSendSession {
    fn start(&mut self, _now: Instant) -> Vec<Output> {
        vec![Output::Event(SessionEvent::Ready {
            runtime_version: None,
            pid: None,
            agents: Vec::new(),
            permission_mode: None,
        })]
    }
    fn on_line(&mut self, _line: &[u8], _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_truncated(&mut self, _len: usize, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_stderr_line(&mut self, _line: &[u8], _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_stdout_closed(&mut self, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_exit(&mut self, _exit: ExitInfo, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn on_tick(&mut self, _now: Instant) -> Vec<Output> {
        Vec::new()
    }
    fn control(&mut self, cmd: Control, _now: Instant) -> Result<Vec<Output>, ControlError> {
        if matches!(cmd, Control::Send { .. }) {
            Err(ControlError::Busy)
        } else {
            Ok(Vec::new())
        }
    }
    fn next_deadline(&self) -> Option<Instant> {
        None
    }
}

fn spawn_sh(root: &Path, script: &str) -> Spawned {
    let _ = org_platform::process::harden_self();
    let env = Environment::new(
        SearchPath::new(Path::new("/usr/bin"), "/usr/bin:/bin".as_ref(), &[]).unwrap(),
        &[("HOME".into(), root.into())],
    )
    .unwrap();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mark = format!("stdin-{}-{nanos}", std::process::id());
    PreparedSpawn::new(
        SpawnSpec {
            program: "/bin/sh".into(),
            args: vec![OsString::from("-c"), script.into()],
            cwd: root.to_owned(),
            environment: env,
        },
        SessionMark::new(mark).unwrap(),
    )
    .unwrap()
    .record_mark(|_| Ok(()))
    .unwrap()
    .spawn()
    .unwrap()
    .record_identity(|_| Ok(()))
    .unwrap()
}

fn delivered_recorded(dir: &Path) -> bool {
    let store = crate::recovery::SessionStore::new(dir, "office-1");
    std::fs::read_to_string(store.history_path("emp-1").unwrap()).is_ok_and(|h| h.contains("d-big"))
}

/// Runs one 1 MiB turn through the pump against `script`, returning once the pump exits.
fn run_big_turn(dir: &Path, script: &str, carryover: bool, during: impl FnOnce()) {
    let spawned = spawn_sh(dir, script);
    let mut ctx = test_pump_ctx(dir, None, None);
    ctx.carryover = carryover.then(|| super::CarryoverDelivery {
        digest: ctx
            .store
            .carryover()
            .pending_carryover("emp-1")
            .unwrap()
            .unwrap()
            .1,
        parts: [super::CarryoverPart {
            text: "x".repeat(LINE_TEXT_BYTES),
            objective: String::new(),
            attachment_ids: Vec::new(),
            task_id: None,
            progress: Default::default(),
            last: true,
        }]
        .into(),
    });
    let (tx, rx) = mpsc::channel();
    assert!(queue_turn_with_attachments(
        &ctx.state,
        &tx,
        QueuedTurn::new("x".repeat(LINE_TEXT_BYTES), Vec::new()),
    ));
    let pump = std::thread::spawn(move || run_pump(spawned, Box::new(OneLineSession), rx, ctx));
    during();
    pump.join().unwrap();
    drop(tx);
}

#[test]
fn a_line_larger_than_the_pipe_reaches_a_slow_reader_whole_before_it_is_marked_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("received");
    let script = format!("sleep 1; head -n1 | wc -c > '{}'", out.display());
    run_big_turn(dir.path(), &script, false, || {
        // The reader is still asleep, so the pipe is full and the line is not yet written.
        std::thread::sleep(Duration::from_millis(500));
        assert!(!delivered_recorded(dir.path()), "delivered before written");
    });
    let line_len = encode_line(&serde_json::json!({ "text": "x".repeat(LINE_TEXT_BYTES) }))
        .unwrap()
        .as_bytes()
        .len();
    let received = std::fs::read_to_string(&out).unwrap();
    assert_eq!(received.trim().parse::<usize>().unwrap(), line_len);
    assert!(delivered_recorded(dir.path()));
}

#[test]
fn a_carryover_whose_opening_turn_fails_to_write_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::recovery::SessionStore::new(dir.path(), "office-1");
    let record = crate::recovery::ContextProjectionRecord {
        employee_id: "emp-1".into(),
        imported_by_name: "Owner".into(),
        imported_by_handle: None,
        imported_by_relation: "owner".into(),
        imported_at: "2026-12-03T00:00:00Z".into(),
        packet: org_agent_runtime::carryover::ContextProjectionPacket::from_manual_document(
            "earlier conversation".into(),
            &org_context_projection::sha256_hex,
        ),
    };
    store.carryover().write_carryover(&record).unwrap();
    // The runtime closes its stdin without reading, so the opening turn's write fails.
    run_big_turn(dir.path(), "exec <&-; sleep 0.5", true, || {});
    assert!(store.carryover().has_carryover("emp-1"));
    assert!(!delivered_recorded(dir.path()));
}

#[test]
fn a_delivery_with_nothing_pending_settles_before_later_events_in_its_batch() {
    let dir = tempfile::tempdir().unwrap();
    let spawned = spawn_sh(dir.path(), "cat > /dev/null");
    let mut stdin = spawned.stdin.clone();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let mut loop_state = super::PumpLoopState::new(false);
    let mut session: Box<dyn Session> = Box::new(OneLineSession);
    super::apply_outputs(
        vec![
            Output::Event(SessionEvent::MidTurnDelivered {
                delivery_id: "d-big".into(),
            }),
            Output::Event(SessionEvent::AssistantText {
                message_id: None,
                text: "after-delivery".into(),
            }),
        ],
        &mut stdin,
        &ctx,
        &mut loop_state,
        &mut session,
    );
    let history = std::fs::read_to_string(ctx.store.history_path("emp-1").unwrap()).unwrap();
    let delivered = history.find("d-big").expect("delivery recorded");
    assert!(
        delivered < history.find("after-delivery").unwrap(),
        "{history}"
    );
}

#[test]
fn a_rejected_final_carryover_requeues_the_folded_launch() {
    let dir = tempfile::tempdir().unwrap();
    let spawned = spawn_sh(dir.path(), "cat > /dev/null");
    let mut stdin = spawned.stdin.clone();
    let ctx = test_pump_ctx(dir.path(), None, None);
    let mut loop_state = super::PumpLoopState::new(false);
    loop_state.ready = true;
    loop_state.carryover = Some(super::CarryoverDelivery {
        digest: "digest".into(),
        parts: [super::CarryoverPart {
            text: "import frame and launch".into(),
            objective: "launch".into(),
            attachment_ids: vec!["att-1".into()],
            task_id: Some("T-1".into()),
            progress: Default::default(),
            last: true,
        }]
        .into(),
    });
    ctx.state.lock().unwrap().queued_turns = 1;
    let mut session: Box<dyn Session> = Box::new(RejectSendSession);
    super::turn::dispatch_next_turn(&mut stdin, &ctx, &mut loop_state, &mut session);
    assert!(loop_state.carryover.is_none());
    assert_eq!(loop_state.pending_turns.len(), 1);
    let queued = &loop_state.pending_turns[0];
    assert_eq!(queued.text, "launch");
    assert_eq!(queued.attachment_ids, ["att-1"]);
    assert_eq!(queued.task_id.as_deref(), Some("T-1"));
    let st = ctx.state.lock().unwrap();
    assert_eq!(st.queued_turns, 1);
    assert_eq!(st.state, org_proto::sessions::SessionState::Running);
    assert!(st.serving_task.is_none());
}

#[test]
fn warm_turn_persists_active_before_control_send_and_resets_on_send_error() {
    use crate::recovery::{ActiveTurnRecord, SessionStore};
    use std::sync::{Arc, Mutex};

    struct InspectOnSendSession {
        store: SessionStore,
        seen: Arc<Mutex<Option<ActiveTurnRecord>>>,
        fail: bool,
    }

    impl Session for InspectOnSendSession {
        fn start(&mut self, _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn on_line(&mut self, _line: &[u8], _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn on_truncated(&mut self, _len: usize, _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn on_stderr_line(&mut self, _line: &[u8], _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn on_stdout_closed(&mut self, _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn on_exit(&mut self, _exit: ExitInfo, _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn on_tick(&mut self, _now: Instant) -> Vec<Output> {
            Vec::new()
        }
        fn control(&mut self, cmd: Control, _now: Instant) -> Result<Vec<Output>, ControlError> {
            if matches!(cmd, Control::Send { .. }) {
                *self.seen.lock().unwrap() = self.store.read_active_turn("emp-1").unwrap();
                if self.fail {
                    return Err(ControlError::Busy);
                }
            }
            Ok(Vec::new())
        }
        fn next_deadline(&self) -> Option<Instant> {
            None
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let spawned = spawn_sh(dir.path(), "cat > /dev/null");
    let mut stdin = spawned.stdin.clone();
    let ctx = test_pump_ctx(dir.path(), None, None);
    ctx.store
        .write_active_turn(&ActiveTurnRecord {
            version: 1,
            employee_id: "emp-1".into(),
            run_id: "run-1".into(),
            session_id: "sess-1".into(),
            runtime_session_id: None,
            mark: "mark-warm".into(),
            pid: Some(4242),
            pgid: Some(4242),
            started_identity: Some("100:1".into()),
            boot_identity: Some("boot-1".into()),
            objective: "turn 1".into(),
            attachment_ids: Vec::new(),
            accepted_commands: Vec::new(),
            resume_attempts: 0,
            consecutive_stalls: 0,
            stall_locked: false,
            recovery_required: false,
            recovery_reason: None,
            wakes: Vec::new(),
            active: false,
            updated_at: "2026-12-05T00:00:00Z".into(),
        })
        .unwrap();

    // Turn 2 on a warm session: `active = true` must be durable before `Control::Send` runs.
    let seen = Arc::new(Mutex::new(None));
    let mut loop_state = super::PumpLoopState::new(false);
    loop_state.ready = true;
    loop_state.turns_dispatched = 1;
    loop_state
        .pending_turns
        .push(QueuedTurn::new("warm turn 2".into(), vec!["att-2".into()]));
    ctx.state.lock().unwrap().queued_turns = 1;
    let mut session: Box<dyn Session> = Box::new(InspectOnSendSession {
        store: ctx.store.clone(),
        seen: Arc::clone(&seen),
        fail: false,
    });
    super::turn::dispatch_next_turn(&mut stdin, &ctx, &mut loop_state, &mut session);
    let during_send = seen
        .lock()
        .unwrap()
        .clone()
        .expect("active-turn record existed during Control::Send");
    assert!(
        during_send.active,
        "warm turn must persist active=true before Control::Send (TASK-333.27)"
    );
    assert_eq!(during_send.objective, "warm turn 2");
    assert_eq!(during_send.attachment_ids, vec!["att-2"]);

    // When `Control::Send` fails, `active` is rolled back to false after releasing the permit.
    let mut loop_state_err = super::PumpLoopState::new(false);
    loop_state_err.ready = true;
    loop_state_err.turns_dispatched = 2;
    loop_state_err
        .pending_turns
        .push(QueuedTurn::text_only("warm turn 3".into()));
    ctx.state.lock().unwrap().queued_turns = 1;
    let mut err_session: Box<dyn Session> = Box::new(InspectOnSendSession {
        store: ctx.store.clone(),
        seen: Arc::clone(&seen),
        fail: true,
    });
    super::turn::dispatch_next_turn(&mut stdin, &ctx, &mut loop_state_err, &mut err_session);
    let after_err = ctx.store.read_active_turn("emp-1").unwrap().unwrap();
    assert!(
        !after_err.active,
        "failed Control::Send must clear active back to false"
    );
}
