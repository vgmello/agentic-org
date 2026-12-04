//! Polling HQ offices for live chat events and emitting their frames.

use std::sync::Arc;

use org_proto::chat::{ChatEventsPoll, ChatEventsPollParams, ChatEventsPollResult};
use org_proto::web::{Feed, ResyncReason};
use serde_json::Value;
use tokio::sync::mpsc;

use super::{
    OfficePollTarget, StreamInput, OFFICE_EVENT_RPC_TIMEOUT, OFFICE_EVENT_WAIT_MS,
    OFFICE_RETRY_BACKOFF,
};
use crate::event_hub::HubEvent;
use crate::ports::{Failure, OfficeFailure, OfficeTransport};
use crate::sse::race_until_closed;

pub(super) fn is_permanent_poll_denial(err: &OfficeFailure) -> bool {
    match err {
        OfficeFailure::BeforeDispatch(Failure::Denied | Failure::NotFound) => true,
        OfficeFailure::Refused(api) => matches!(
            api.code,
            org_proto::ErrorCode::NotAuthorized | org_proto::ErrorCode::NotBound
        ),
        _ => false,
    }
}

pub(super) async fn poll_office_loop(
    offices: Arc<dyn OfficeTransport>,
    target: OfficePollTarget,
    tx: mpsc::Sender<StreamInput>,
    office_messaging: bool,
) {
    let mut after_org = target.initial_org;
    let mut after_live = target.initial_live;
    let mut after_presence: Option<u64> = None;
    let mut first = true;
    loop {
        if tx.is_closed() {
            break;
        }
        // First request bootstraps current cursors immediately; subsequent requests block on
        // the office's `FeedWake` condvar and wake within <1 ms on any committed change (`TASK-140`).
        let wait_ms = (!first).then_some(OFFICE_EVENT_WAIT_MS);
        first = false;
        let params = ChatEventsPollParams {
            after_org_seq: after_org.map(|org| org.seq),
            after_live_seq: after_live.as_ref().map(|live| live.seq),
            after_presence_seq: after_presence,
            wait_ms,
        };
        let Some(call_res) = race_until_closed(
            &tx,
            offices.call_typed_with_timeout::<ChatEventsPoll>(
                &target.auth,
                &target.office_id,
                &params,
                true,
                OFFICE_EVENT_RPC_TIMEOUT,
            ),
        )
        .await
        else {
            break;
        };
        let mut res = match call_res {
            Ok(res) => res,
            Err(err) => {
                if is_permanent_poll_denial(&err) {
                    let _ = tx.send(StreamInput::OfficeEnded).await;
                    break;
                }
                if race_until_closed(&tx, tokio::time::sleep(OFFICE_RETRY_BACKOFF))
                    .await
                    .is_none()
                {
                    break;
                }
                continue;
            }
        };
        let cursorless_bootstrap = after_org.is_none();
        // A position from another organization epoch is lost: its sequence counts a different log.
        if after_org.is_some_and(|org| org.epoch != res.org_epoch) {
            res.snapshot_required = true;
            res.org_changes.clear();
        }
        // Sequences restart with each office start: a position from another start is lost.
        if after_live
            .as_ref()
            .is_some_and(|live| live.incarnation != res.live_incarnation)
        {
            res.live_lost = true;
            res.messages_received.clear();
            res.message_states.clear();
            res.inbox_changes.clear();
        }
        let live_after = after_live.map(|live| live.seq);
        let org = match res.org_changes.last() {
            Some(change) if !res.snapshot_required => change.position,
            _ => org_proto::org::Position {
                epoch: res.org_epoch,
                seq: res.org_head_seq,
            },
        };
        after_org = Some(org);
        after_live = Some(org_proto::feed_position::MessagingPosition {
            incarnation: res.live_incarnation.clone(),
            seq: res.live_head_seq,
        });
        after_presence = Some(res.presence_head_seq);
        if !emit_poll_result(
            &target.org_id,
            org,
            cursorless_bootstrap,
            office_messaging && cursorless_bootstrap,
            live_after,
            res,
            &tx,
        )
        .await
        {
            break;
        }
    }
}

pub(super) async fn emit_poll_resyncs(
    org_id: &str,
    snapshot_required: bool,
    live_lost: bool,
    tx: &mpsc::Sender<StreamInput>,
) -> bool {
    if snapshot_required {
        let ev = HubEvent::OrgResync {
            org_id: org_id.to_owned(),
            feed: Feed::Organization,
            reason: ResyncReason::SnapshotRequired,
        };
        if tx.send(StreamInput::Event(ev)).await.is_err() {
            return false;
        }
    }
    if live_lost {
        let ev = HubEvent::OrgResync {
            org_id: org_id.to_owned(),
            feed: Feed::Messaging,
            reason: ResyncReason::SnapshotRequired,
        };
        if tx.send(StreamInput::Event(ev)).await.is_err() {
            return false;
        }
    }
    true
}

/// Message, state and inbox-hint frames of one poll. Only the last frame carries the poll's head:
/// earlier frames carry the poll's start, so a reconnect mid-batch replays the rest, never skips it.
pub(super) async fn emit_poll_messaging_events(
    org_id: &str,
    live_after: Option<u64>,
    live_head_seq: u64,
    res: &ChatEventsPollResult,
    tx: &mpsc::Sender<StreamInput>,
) -> bool {
    let frames: Vec<(&str, Value)> = res
        .messages_received
        .iter()
        .map(|m| ("message.received", serde_json::to_value(m)))
        .chain(
            res.message_states
                .iter()
                .map(|s| ("message.state_changed", serde_json::to_value(s))),
        )
        .chain(
            res.inbox_changes
                .iter()
                .map(|i| ("inbox.changed", serde_json::to_value(i))),
        )
        .map(|(event, data)| (event, data.unwrap_or(Value::Null)))
        .collect();
    let last = frames.len().saturating_sub(1);
    let start = live_after.unwrap_or(live_head_seq).min(live_head_seq);
    for (index, (event, data)) in frames.into_iter().enumerate() {
        let seq = if index == last { live_head_seq } else { start };
        let ev = HubEvent::MessagingEvent {
            org_id: org_id.to_owned(),
            cursor: format!("msg:{org_id}:{}:{seq}", res.live_incarnation),
            event: event.to_owned(),
            data,
        };
        if tx.send(StreamInput::Event(ev)).await.is_err() {
            return false;
        }
    }
    true
}

pub(super) async fn emit_poll_inbox_and_presence(
    org_id: &str,
    org: org_proto::org::Position,
    presence_head_seq: u64,
    inbox_changes: Vec<org_proto::inbox::InboxChangedData>,
    presence_changes: Vec<org_proto::directory::MemberPresenceChangedData>,
    activity_changes: Vec<org_proto::sessions::MemberActivityChangedData>,
    tx: &mpsc::Sender<StreamInput>,
) -> bool {
    for inbox in inbox_changes {
        let data = serde_json::to_value(&inbox).unwrap_or(Value::Null);
        let cursor = format!("org:{org_id}:{}:{}", org.epoch, org.seq);
        let ev_org = HubEvent::OrganizationChanged {
            org_id: org_id.to_owned(),
            cursor,
            event: "inbox.changed".to_owned(),
            data,
        };
        if tx.send(StreamInput::Event(ev_org)).await.is_err() {
            return false;
        }
    }
    for presence in presence_changes {
        let data = serde_json::to_value(&presence).unwrap_or(Value::Null);
        let ev = HubEvent::PresenceChanged {
            org_id: org_id.to_owned(),
            cursor: format!("presence:{org_id}:{presence_head_seq}"),
            data,
        };
        if tx.send(StreamInput::Event(ev)).await.is_err() {
            return false;
        }
    }
    // Agents' coalesced coarse activity, as the office scoped it to this caller (`TASK-103`).
    for activity in activity_changes {
        let data = serde_json::to_value(&activity).unwrap_or(Value::Null);
        let ev = HubEvent::ActivityChanged {
            org_id: org_id.to_owned(),
            cursor: format!("presence:{org_id}:{presence_head_seq}"),
            data,
        };
        if tx.send(StreamInput::Event(ev)).await.is_err() {
            return false;
        }
    }
    true
}

pub(super) async fn emit_poll_result(
    org_id: &str,
    org: org_proto::org::Position,
    cursorless_bootstrap: bool,
    messaging_bootstrap: bool,
    live_after: Option<u64>,
    mut res: ChatEventsPollResult,
    tx: &mpsc::Sender<StreamInput>,
) -> bool {
    // A cursorless subscriber starts fresh: it may have read before the poll's baselines, so it
    // reloads once. Clients avoid this by subscribing from a load's `org_position`.
    let needs_org_refresh = cursorless_bootstrap || res.snapshot_required;
    // An organization cursor without a messaging one would start messaging at the head and
    // miss messages sent during the load, so that subscriber reloads its messaging view once.
    // An office-scoped CLI waits for its own messaging baseline before taking its snapshot.
    let live_unanchored = live_after.is_none() && !cursorless_bootstrap;
    if !emit_poll_resyncs(
        org_id,
        needs_org_refresh,
        res.live_lost || live_unanchored || messaging_bootstrap,
        tx,
    )
    .await
    {
        return false;
    }
    for change in std::mem::take(&mut res.org_changes) {
        let cursor = format!(
            "org:{org_id}:{}:{}",
            change.position.epoch, change.position.seq
        );
        let data = serde_json::to_value(&change).unwrap_or(Value::Null);
        let ev = HubEvent::OrganizationChanged {
            org_id: org_id.to_owned(),
            cursor,
            event: "org.changed".to_owned(),
            data,
        };
        if tx.send(StreamInput::Event(ev)).await.is_err() {
            return false;
        }
    }
    if !emit_poll_messaging_events(org_id, live_after, res.live_head_seq, &res, tx).await {
        return false;
    }
    emit_poll_inbox_and_presence(
        org_id,
        org,
        res.presence_head_seq,
        res.inbox_changes,
        res.presence_changes,
        res.activity_changes,
        tx,
    )
    .await
}
