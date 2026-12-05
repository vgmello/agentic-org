//! SSE-backed implementation of the shared watch reader's held-read contract.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use hyper::{body::Incoming, Method};
use org_command::Refusal;
use org_proto::{
    directory::WhoResult,
    msg::{
        HeaderPage, MessageHeader, MessageLifecycleState, MessageReceivedData, MsgGetResult,
        MsgWaitParams, MsgWaitResult, MAX_PAGE_LIMIT,
    },
    web::{EventFrame, Feed, Scope, SessionView, StreamRequest, Subscription},
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{decode, encode, unavailable, RemoteTransport};

const MAX_FRAME: usize = 1024 * 1024;

pub(super) struct WatchReader {
    stream: Incoming,
    buffer: Vec<u8>,
    pending: VecDeque<MessageHeader>,
    employee_id: String,
    from_id: Option<String>,
    scope: Scope,
}

impl WatchReader {
    pub(super) fn open(
        transport: &RemoteTransport,
        params: &MsgWaitParams,
    ) -> Result<Self, Refusal> {
        let response = transport
            .client
            .request(
                Method::GET,
                "/api/v1/session",
                Zeroizing::new(Vec::new()),
                Some(&transport.session),
            )
            .map_err(unavailable)?;
        let session: SessionView = decode(&transport.client, response)?;
        if session.instance_id != transport.session.instance_id {
            return Err(unavailable("Saved session belongs to a different instance"));
        }
        let employee_id = session
            .organizations
            .into_iter()
            .find(|org| {
                org.org_id == transport.session.org_id
                    && org.office_ids.contains(&transport.session.office_id)
            })
            .map(|org| org.employee_id)
            .ok_or_else(|| unavailable("Selected office is no longer authorized"))?;
        let from_id = if let Some(from) = &params.from {
            let directory: WhoResult =
                serde_json::from_value(transport.call("who", json!({"member": from}))?)
                    .map_err(|_| unavailable("Invalid sender lookup"))?;
            Some(
                directory
                    .members
                    .into_iter()
                    .next()
                    .ok_or_else(|| unavailable("Sender was not found"))?
                    .id,
            )
        } else {
            None
        };
        let scope = Scope::Office {
            instance_id: transport.session.instance_id.clone(),
            org_id: transport.session.org_id.clone(),
            office_id: transport.session.office_id.clone(),
        };
        let body = encode(&StreamRequest {
            subscriptions: vec![Subscription {
                scope: scope.clone(),
                feed: Feed::Messaging,
                cursor: None,
            }],
        })
        .map_err(unavailable)?;
        let response = transport
            .client
            .request(
                Method::POST,
                "/api/v1/events/stream",
                body,
                Some(&transport.session),
            )
            .map_err(unavailable)?;
        if !response.status().is_success() {
            return decode::<Value>(&transport.client, response)
                .and_then(|_| Err(unavailable("Remote event stream was refused")));
        }
        if !response
            .headers()
            .get(hyper::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"))
        {
            return Err(unavailable("Server did not return an event stream"));
        }
        // The server emits a messaging resync after establishing its live baseline. Snapshot
        // only then: a message arriving just before that baseline cannot fall between them.
        Ok(Self {
            stream: response.into_body(),
            buffer: Vec::new(),
            pending: VecDeque::new(),
            employee_id,
            from_id,
            scope,
        })
    }

    fn eligible(&self, header: &MessageHeader, params: &MsgWaitParams) -> bool {
        header.to_member_id == self.employee_id
            && header.state == MessageLifecycleState::Unread
            && header.local_seq > params.after_seq.unwrap_or(0)
            && (!params.urgent_only || header.urgent)
            && self
                .from_id
                .as_ref()
                .is_none_or(|from| &header.from_member_id == from)
    }

    fn reload(
        &mut self,
        transport: &RemoteTransport,
        params: &MsgWaitParams,
    ) -> Result<(), Refusal> {
        let mut cursor = None;
        let mut headers = Vec::new();
        loop {
            let page: HeaderPage = serde_json::from_value(transport.call(
                "msg.inbox",
                json!({"from": params.from, "cursor": cursor, "limit": MAX_PAGE_LIMIT}),
            )?)
            .map_err(|_| unavailable("Invalid remote inbox snapshot"))?;
            let older_than_cursor = page
                .headers
                .iter()
                .any(|header| header.local_seq <= params.after_seq.unwrap_or(0));
            headers.extend(
                page.headers
                    .into_iter()
                    .filter(|header| self.eligible(header, params)),
            );
            if older_than_cursor || page.next_cursor.is_none() {
                break;
            }
            if cursor.is_some_and(|old| page.next_cursor.is_some_and(|next| next >= old)) {
                return Err(unavailable("Remote inbox cursor did not advance"));
            }
            cursor = page.next_cursor;
        }
        headers.sort_by_key(|header| header.local_seq);
        headers.dedup_by_key(|header| header.local_seq);
        self.pending = headers.into();
        Ok(())
    }

    fn next_frame(
        &mut self,
        transport: &RemoteTransport,
        remaining: Duration,
    ) -> Result<Option<EventFrame>, Refusal> {
        let deadline = Instant::now() + remaining;
        loop {
            if let Some(end) = self.buffer.windows(2).position(|pair| pair == b"\n\n") {
                if end > MAX_FRAME {
                    return Err(unavailable("Remote event frame exceeds limit"));
                }
                let frame: Vec<_> = self.buffer.drain(..end + 2).collect();
                let text =
                    std::str::from_utf8(&frame).map_err(|_| unavailable("Invalid SSE frame"))?;
                if let Some(data) = text.lines().find_map(|line| line.strip_prefix("data: ")) {
                    return serde_json::from_str(data)
                        .map(Some)
                        .map_err(|_| unavailable("Invalid SSE data"));
                }
                continue;
            }
            if self.buffer.len() > MAX_FRAME {
                return Err(unavailable("Remote event frame exceeds limit"));
            }
            let Some(chunk) = transport
                .client
                .next_chunk(
                    &mut self.stream,
                    deadline.saturating_duration_since(Instant::now()),
                )
                .map_err(unavailable)?
            else {
                return Ok(None);
            };
            self.buffer.extend_from_slice(&chunk);
        }
    }

    pub(super) fn wait(
        &mut self,
        transport: &RemoteTransport,
        params: MsgWaitParams,
    ) -> Result<MsgWaitResult, Refusal> {
        let deadline = Instant::now() + Duration::from_millis(params.timeout_ms);
        loop {
            while let Some(header) = self.pending.pop_front() {
                if !self.eligible(&header, &params) {
                    continue;
                }
                let MsgGetResult { message } = serde_json::from_value::<MsgGetResult>(
                    transport.call("msg.get", json!({"id": header.id}))?,
                )
                .map_err(|_| unavailable("Invalid watch message"))?;
                if self.eligible(&message.header, &params) {
                    return Ok(MsgWaitResult {
                        message: Some(message),
                    });
                }
            }
            let Some(frame) = self.next_frame(
                transport,
                deadline.saturating_duration_since(Instant::now()),
            )?
            else {
                return Ok(MsgWaitResult { message: None });
            };
            match frame {
                EventFrame::SessionEnded { .. } => return Err(unavailable("Remote session ended")),
                EventFrame::Unavailable { .. } => {
                    return Err(unavailable("Remote messaging feed is unavailable"))
                }
                EventFrame::Resync {
                    scope,
                    feed: Feed::Messaging,
                    ..
                } if scope.known() == Some(&self.scope) => self.reload(transport, &params)?,
                EventFrame::Change {
                    scope,
                    feed: Feed::Messaging,
                    event,
                    data,
                    ..
                } if scope.known() == Some(&self.scope) => {
                    if event == "message.received" {
                        let received: MessageReceivedData = serde_json::from_value(data)
                            .map_err(|_| unavailable("Invalid message event"))?;
                        if self.eligible(&received.header, &params) {
                            self.pending.push_back(received.header);
                        }
                    } else if event == "message.state_changed"
                        && data["to_member_id"] == self.employee_id
                        && data["state"] == "unread"
                    {
                        self.reload(transport, &params)?;
                    }
                }
                _ => (),
            }
        }
    }
}
