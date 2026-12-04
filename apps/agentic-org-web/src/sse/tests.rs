use super::*;
use http_body_util::BodyExt;
use org_proto::web::ResyncReason;

#[test]
fn sse_stream_emits_ready_live_org_change_and_closes_on_session_ended() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let hub = EventHub::default();
        let req = StreamRequest {
            subscriptions: vec![
                Subscription {
                    scope: Scope::Organization {
                        instance_id: "inst-1".into(),
                        org_id: "org-1".into(),
                    },
                    feed: Feed::Organization,
                    cursor: None,
                },
                Subscription {
                    scope: Scope::Organization {
                        instance_id: "inst-1".into(),
                        org_id: "org-1".into(),
                    },
                    feed: Feed::Messaging,
                    cursor: None,
                },
                Subscription {
                    scope: Scope::Organization {
                        instance_id: "inst-1".into(),
                        org_id: "org-1".into(),
                    },
                    feed: Feed::Presence,
                    cursor: None,
                },
            ],
        };
        let mut linked = BTreeSet::new();
        linked.insert("org-1".to_owned());
        assert!(authorize_subscriptions(&req, "inst-1", &linked));

        let response = open_stream(&hub, "inst-1".into(), "sess-1".into(), req);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(CONTENT_TYPE).unwrap(),
            "text/event-stream; charset=utf-8"
        );
        let mut body = response.into_body();
        let ready = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let ready_text = std::str::from_utf8(&ready).unwrap();
        assert!(ready_text.starts_with("event: frame\ndata: "));
        assert!(ready_text.contains("\"type\":\"ready\""), "{ready_text}");

        hub.publish(HubEvent::OrganizationChanged {
            org_id: "org-1".into(),
            cursor: "org:org-1:1:2".into(),
            event: "team.created".into(),
            data: serde_json::json!({ "operation_id": "op-1" }),
        });
        let change = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let change_text = std::str::from_utf8(&change).unwrap();
        assert!(change_text.contains("\"type\":\"change\""), "{change_text}");
        assert!(change_text.contains("\"team.created\""), "{change_text}");

        hub.publish(HubEvent::MessagingEvent {
            org_id: "org-1".into(),
            cursor: "msg:org-1:1".into(),
            event: "message.received".into(),
            data: serde_json::json!({ "header": { "id": "m1" } }),
        });
        let msg_frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let msg_text = std::str::from_utf8(&msg_frame).unwrap();
        assert!(msg_text.contains("\"message.received\""), "{msg_text}");
        assert!(!msg_text.contains("\"body\""), "{msg_text}");

        hub.publish(HubEvent::PresenceChanged {
            org_id: "org-1".into(),
            cursor: "presence:org-1:1".into(),
            data: serde_json::json!({ "member_id": "e1", "presence": "working" }),
        });
        let pres_frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let pres_text = std::str::from_utf8(&pres_frame).unwrap();
        assert!(
            pres_text.contains("\"member.presence_changed\""),
            "{pres_text}"
        );

        // Another session ending does not close this stream.
        hub.publish(HubEvent::SessionEnded {
            session_id: "sess-other".into(),
        });
        // This session ending emits session_ended and closes the stream.
        hub.publish(HubEvent::SessionEnded {
            session_id: "sess-1".into(),
        });
        let ended = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let ended_text = std::str::from_utf8(&ended).unwrap();
        assert!(
            ended_text.contains("\"type\":\"session_ended\""),
            "{ended_text}"
        );
        assert!(body.frame().await.is_none());
    });
}

#[test]
fn sse_stream_filters_org_resync_to_subscribed_feeds() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let hub = EventHub::default();
        let req = StreamRequest {
            subscriptions: vec![Subscription {
                scope: Scope::Organization {
                    instance_id: "inst-1".into(),
                    org_id: "org-1".into(),
                },
                feed: Feed::Messaging,
                cursor: None,
            }],
        };
        let response = open_stream(&hub, "inst-1".into(), "sess-2".into(), req);
        let mut body = response.into_body();
        let _ready = body.frame().await.unwrap().unwrap();

        // Unsubscribed feed (Organization) must NOT emit a resync frame.
        hub.publish(HubEvent::OrgResync {
            org_id: "org-1".into(),
            feed: Feed::Organization,
            reason: ResyncReason::SnapshotRequired,
        });
        // Subscribed feed (Messaging) MUST emit a resync frame.
        hub.publish(HubEvent::OrgResync {
            org_id: "org-1".into(),
            feed: Feed::Messaging,
            reason: ResyncReason::SnapshotRequired,
        });
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let text = std::str::from_utf8(&frame).unwrap();
        assert!(text.contains("\"type\":\"resync\""), "{text}");
        assert!(text.contains("\"feed\":\"messaging\""), "{text}");
    });
}

fn org_sub(feed: Feed) -> Subscription {
    Subscription {
        scope: Scope::Organization {
            instance_id: "inst-1".into(),
            org_id: "org-1".into(),
        },
        feed,
        cursor: None,
    }
}

fn activity_data(member: &str) -> serde_json::Value {
    serde_json::json!({
        "member_id": member, "phase": "running_tool", "active_tool_name": "Bash",
        "supports_steer": true, "changed_at": "2026-11-27T10:00:00Z"
    })
}

/// Agents' live activity (`TASK-103`) reaches a stream through the `EventBus` seam as
/// `member.activity_changed` on its organization's `presence` feed only.
#[test]
fn the_presence_feed_carries_agent_activity_through_the_event_bus() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let bus = InMemoryEventBus::default();
        let req = StreamRequest {
            subscriptions: vec![org_sub(Feed::Presence)],
        };
        let response = open_stream_on_bus(&bus, "inst-1".into(), "s".into(), req, None, vec![]);
        let mut body = response.into_body();
        let _ready = body.frame().await.unwrap().unwrap();

        // Another organization's activity never reaches this stream.
        bus.publish(HubEvent::ActivityChanged {
            org_id: "org-2".into(),
            cursor: "presence:org-2:1".into(),
            data: activity_data("other-org-agent"),
        });
        bus.publish(HubEvent::ActivityChanged {
            org_id: "org-1".into(),
            cursor: "presence:org-1:4".into(),
            data: activity_data("ada"),
        });
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let text = std::str::from_utf8(&frame).unwrap();
        assert!(
            text.contains("\"event\":\"member.activity_changed\""),
            "{text}"
        );
        assert!(text.contains("\"feed\":\"presence\""), "{text}");
        assert!(text.contains("\"cursor\":\"presence:org-1:4\""), "{text}");
        assert!(text.contains("\"member_id\":\"ada\""), "{text}");
        assert!(!text.contains("other-org-agent"), "{text}");
    });
}

#[test]
fn a_stream_without_the_presence_feed_never_gets_agent_activity() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let bus = InMemoryEventBus::default();
        let req = StreamRequest {
            subscriptions: vec![org_sub(Feed::Messaging)],
        };
        let response = open_stream_on_bus(&bus, "inst-1".into(), "s".into(), req, None, vec![]);
        let mut body = response.into_body();
        let _ready = body.frame().await.unwrap().unwrap();
        bus.publish(HubEvent::ActivityChanged {
            org_id: "org-1".into(),
            cursor: "presence:org-1:4".into(),
            data: activity_data("ada"),
        });
        bus.publish(HubEvent::MessagingEvent {
            org_id: "org-1".into(),
            cursor: "msg:org-1:1".into(),
            event: "message.received".into(),
            data: serde_json::json!({ "header": { "id": "m1" } }),
        });
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        let text = std::str::from_utf8(&frame).unwrap();
        assert!(text.contains("\"message.received\""), "{text}");
        assert!(!text.contains("activity_changed"), "{text}");
    });
}

#[test]
fn a_cursorless_office_poll_reconciles_organization_access_after_bootstrap() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, mut rx) = mpsc::channel::<StreamInput>(2);
        let result = org_proto::chat::ChatEventsPollResult {
            org_head_seq: 4,
            org_epoch: 1,
            live_head_seq: 3,
            live_incarnation: "inc-a".into(),
            presence_head_seq: 2,
            snapshot_required: false,
            live_lost: false,
            org_changes: Vec::new(),
            messages_received: Vec::new(),
            message_states: Vec::new(),
            presence_changes: Vec::new(),
            activity_changes: Vec::new(),
            inbox_changes: Vec::new(),
        };
        assert!(
            office_poll::emit_poll_result(
                "org-1",
                org_proto::org::Position { epoch: 1, seq: 1 },
                true,
                false,
                None,
                result.clone(),
                &tx
            )
            .await
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            StreamInput::Event(HubEvent::OrgResync {
                org_id,
                feed: Feed::Organization,
                reason: ResyncReason::SnapshotRequired,
            }) if org_id == "org-1"
        ));
        // A browser bootstrap keeps its old organization-only resync contract.
        assert!(matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
        // The native CLI waits for an explicit messaging baseline before loading its inbox.
        assert!(office_poll::emit_poll_result("org-1", org_proto::org::Position { epoch: 1, seq: 1 }, true, true, None, result.clone(), &tx).await);
        assert!(matches!(rx.try_recv().unwrap(), StreamInput::Event(HubEvent::OrgResync { feed: Feed::Organization, .. })));
        assert!(matches!(rx.try_recv().unwrap(), StreamInput::Event(HubEvent::OrgResync { org_id, feed: Feed::Messaging, reason: ResyncReason::SnapshotRequired }) if org_id == "org-1"));
        assert!(
            office_poll::emit_poll_result(
                "org-1",
                org_proto::org::Position { epoch: 1, seq: 1 },
                false,
                false,
                Some(3),
                result,
                &tx
            )
            .await
        );
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    });
}

/// An office poll's activity changes become presence-feed events at the poll's presence head,
/// exactly as the office scoped them (no tool detail added or kept back here).
#[test]
fn office_poll_activity_changes_become_presence_events() {
    use org_proto::sessions::{ActivityPhase, MemberActivityChangedData};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, mut rx) = mpsc::channel::<StreamInput>(8);
        let res = org_proto::chat::ChatEventsPollResult {
            org_head_seq: 1,
            org_epoch: 1,
            live_head_seq: 0,
            live_incarnation: "inc-a".into(),
            presence_head_seq: 7,
            snapshot_required: false,
            live_lost: false,
            org_changes: Vec::new(),
            messages_received: Vec::new(),
            message_states: Vec::new(),
            presence_changes: Vec::new(),
            activity_changes: vec![MemberActivityChangedData {
                member_id: "tess".into(),
                phase: Some(ActivityPhase::RunningTool),
                active_tool_name: None,
                active_tool_started_at: None,
                supports_steer: true,
                changed_at: "2026-11-27T10:00:00Z".into(),
            }],
            inbox_changes: Vec::new(),
        };
        assert!(
            office_poll::emit_poll_result(
                "org-1",
                org_proto::org::Position { epoch: 1, seq: 1 },
                false,
                false,
                Some(0),
                res,
                &tx
            )
            .await
        );
        let Some(StreamInput::Event(HubEvent::ActivityChanged {
            org_id,
            cursor,
            data,
        })) = rx.recv().await
        else {
            panic!("expected an activity event");
        };
        assert_eq!(org_id, "org-1");
        assert_eq!(cursor, "presence:org-1:7");
        assert_eq!(data["phase"], "running_tool");
        assert!(data.get("active_tool_name").is_none());
    });
}

#[test]
fn organization_resume_cursor_yields_its_position_only_for_the_same_organization() {
    let cursor = ResumeCursor::parse("org:org-1:1:100".to_owned()).unwrap();
    assert_eq!(
        parse_org_cursor(&cursor, "org-1"),
        Some(org_proto::org::Position { epoch: 1, seq: 100 })
    );
    assert_eq!(parse_org_cursor(&cursor, "org-2"), None);
    let live = ResumeCursor::parse("org:org-1:live".to_owned()).unwrap();
    assert_eq!(parse_org_cursor(&live, "org-1"), None);
    let msg = ResumeCursor::parse("msg:org-1:inc-a:7".to_owned()).unwrap();
    assert_eq!(
        parse_msg_cursor(&msg, "org-1"),
        Some(org_proto::feed_position::MessagingPosition {
            incarnation: "inc-a".into(),
            seq: 7
        })
    );
    assert_eq!(parse_msg_cursor(&msg, "org-2"), None);
    assert_eq!(parse_msg_cursor(&cursor, "org-1"), None);
}

/// Only a batch's last messaging frame carries the poll head, so a reconnect mid-batch replays
/// the unsent rest instead of skipping it.
#[test]
fn a_messaging_batch_advances_its_cursor_only_on_the_last_frame() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, mut rx) = mpsc::channel::<StreamInput>(8);
        let hint = org_proto::inbox::InboxChangedData {
            counts: Default::default(),
            as_of: org_proto::inbox::InboxPosition {
                epoch: "e".into(),
                seq: 1,
            },
            degraded: Vec::new(),
        };
        let res = org_proto::chat::ChatEventsPollResult {
            org_head_seq: 1,
            org_epoch: 1,
            live_head_seq: 9,
            live_incarnation: "inc-a".into(),
            presence_head_seq: 0,
            snapshot_required: false,
            live_lost: false,
            org_changes: Vec::new(),
            messages_received: Vec::new(),
            message_states: Vec::new(),
            presence_changes: Vec::new(),
            activity_changes: Vec::new(),
            inbox_changes: vec![hint.clone(), hint],
        };
        assert!(
            office_poll::emit_poll_result(
                "org-1",
                org_proto::org::Position { epoch: 1, seq: 1 },
                false,
                false,
                Some(5),
                res,
                &tx
            )
            .await
        );
        let mut cursors = Vec::new();
        while let Ok(StreamInput::Event(ev)) = rx.try_recv() {
            if let HubEvent::MessagingEvent { cursor, .. } = ev {
                cursors.push(cursor);
            }
        }
        assert_eq!(cursors, ["msg:org-1:inc-a:5", "msg:org-1:inc-a:9"]);
    });
}

#[test]
fn office_messaging_frames_keep_exact_selected_office_scope() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let scope = Scope::Office { instance_id: "instance".into(), org_id: "org".into(), office_id: "satellite".into() };
        let subscriptions = [Subscription { scope: scope.clone(), feed: Feed::Messaging, cursor: None }];
        let (tx, mut rx) = mpsc::channel(2);
        let mut seq = 0;
        assert!(deliver::deliver_hub_event(&tx, &subscriptions, "instance", "session", &mut seq,
            HubEvent::MessagingEvent { org_id: "org".into(), cursor: "msg:org:inc:2".into(), event: "message.received".into(), data: serde_json::json!({}) }).await);
        let bytes = rx.recv().await.unwrap();
        let frame: EventFrame = serde_json::from_str(std::str::from_utf8(&bytes).unwrap().lines().find_map(|line| line.strip_prefix("data: ")).unwrap()).unwrap();
        assert!(matches!(frame, EventFrame::Change { scope: frame_scope, feed: Feed::Messaging, .. } if frame_scope.known() == Some(&scope)));
        assert!(deliver::deliver_hub_event(&tx, &subscriptions, "instance", "session", &mut seq,
            HubEvent::OrgResync { org_id: "org".into(), feed: Feed::Messaging, reason: ResyncReason::SnapshotRequired }).await);
        let bytes = rx.recv().await.unwrap();
        let frame: EventFrame = serde_json::from_str(std::str::from_utf8(&bytes).unwrap().lines().find_map(|line| line.strip_prefix("data: ")).unwrap()).unwrap();
        assert!(matches!(frame, EventFrame::Resync { scope: frame_scope, feed: Feed::Messaging, .. } if frame_scope.known() == Some(&scope)));
    });
}
