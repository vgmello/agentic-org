//! Host-channel negotiation and per-request, grant-verified owner authority.
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use org_proto::{frame, ApiError, ErrorCode, Hello, HelloResult, Request, Response};

use super::auth::Binding;
use super::held::{CancelOnDrop, Held, Place};
use super::shared::Shared;
use super::wire::{internal, send, snapshot_unavailable_response};
use crate::follow::Timing;
use crate::msg_calls;
mod authority;
use crate::revocations::Revocations;

/// Maximum concurrent push-woken `chat.events_poll` waiters on one multiplexed host channel.
const MAX_HELD_EVENT_POLLS: usize = 16;

pub(crate) struct HostChannel {
    pub _channel_id: String,
    pub _kind: org_office_launch::ChannelKind,
    pub hello: HelloResult,
    pub _revocations: Arc<Mutex<Revocations>>,
}

struct RequestSlot<'a> {
    active: &'a AtomicUsize,
}

impl Drop for RequestSlot<'_> {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn is_blocking_events_poll(request: &Request) -> bool {
    let chat_poll = request.is::<org_proto::chat::ChatEventsPoll>()
        && request
            .params::<org_proto::chat::ChatEventsPoll>()
            .ok()
            .and_then(|p| p.wait_ms)
            .is_some_and(|ms| ms > 0);
    let tess_poll = request.is::<org_proto::tess::TessTurnEvents>()
        && request
            .params::<org_proto::tess::TessTurnEvents>()
            .ok()
            .and_then(|p| p.wait_ms)
            .is_some_and(|ms| ms > 0);
    let copilot = request.is::<org_proto::copilot::CopilotFeatures>()
        || request.is::<org_proto::copilot::CopilotDraft>();
    let msg_wait = request.is::<org_proto::msg::MsgWait>();
    chat_poll || tess_poll || copilot || msg_wait
}

fn finish_host_msg_wait(
    shared: &Shared,
    owner: &str,
    channel_stop: &std::sync::atomic::AtomicBool,
    held_waits: &Held,
    request: &Request,
) -> Response {
    if let Some(unavailable) = snapshot_unavailable_response(shared, request.id) {
        return unavailable;
    }
    let Some(mailbox) = &shared.ports.mailbox else {
        return msg_calls::unsupported(request.id);
    };
    let wait = match msg_calls::begin_wait(request, Some(owner)) {
        Ok(wait) => wait,
        Err(refusal) => return refusal,
    };
    let (cancel, cancellation) = org_mailbox::cancellation_pair();
    let Some(number) = held_waits.start(cancel) else {
        return Response::error(
            request.id,
            ApiError::new(
                ErrorCode::Unavailable,
                "too many calls are held on this connection",
            ),
        );
    };
    let _place = Place(held_waits, number);
    if channel_stop.load(Ordering::SeqCst) {
        held_waits.cancel_all();
    }
    msg_calls::finish_wait(request.id, mailbox, wait, &cancellation)
}

fn dispatch_held_poll(
    shared: &Shared,
    owner: &str,
    channel_stop: &Arc<std::sync::atomic::AtomicBool>,
    held_waits: &Held,
    request: &Request,
) -> Response {
    let id = request.id;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if request.is::<org_proto::msg::MsgWait>() {
            return finish_host_msg_wait(shared, owner, channel_stop, held_waits, request);
        }
        let dispatched = if request.is::<org_proto::tess::TessTurnEvents>() {
            shared
                .ports
                .tess
                .as_ref()
                .and_then(|tess| tess(Some(owner), true, channel_stop, None, request))
        } else if request.is::<org_proto::copilot::CopilotFeatures>()
            || request.is::<org_proto::copilot::CopilotDraft>()
        {
            shared
                .ports
                .copilot
                .as_ref()
                .and_then(|copilot| copilot(Some(owner), request))
        } else {
            shared
                .ports
                .chat
                .as_ref()
                .and_then(|chat| chat(Some(owner), true, channel_stop, request))
        };
        dispatched.unwrap_or_else(|| {
            Response::error(
                id,
                ApiError::new(
                    ErrorCode::UnknownMethod,
                    format!("this office does not know `{}`", request.method),
                ),
            )
        })
    }))
    .unwrap_or_else(|_| internal(id))
}

fn answer_held_poll(
    request: &Request,
    shared: &Shared,
    context: &HostChannel,
    channel_stop: &Arc<std::sync::atomic::AtomicBool>,
    held_waits: &Held,
) -> Response {
    let Some(office) = shared.hello.office.as_ref() else {
        return refuse(request.id, ErrorCode::NotAuthorized);
    };
    let checks = authority::Live {
        shared,
        revocations: &context._revocations,
    };
    let owner = match authority::authorize_request(
        request,
        &context._channel_id,
        &office.office,
        &checks,
    ) {
        Ok(owner) => owner,
        Err(refusal) => return refuse_auth(request.id, refusal),
    };
    if !matches!(allowed(request), HostPolicy::Serve) {
        return refuse(request.id, ErrorCode::NotAuthorized);
    }
    let answer = dispatch_held_poll(shared, &owner, channel_stop, held_waits, request);
    // Re-run full live authorization (session revocation, grant expiry, and live person
    // membership) before emitting any held event frame so offboarded/removed persons and
    // revoked browser sessions never receive post-revocation events (`doc-7` #9).
    if authority::authorize_request(request, &context._channel_id, &office.office, &checks).is_ok()
    {
        answer
    } else {
        refuse(request.id, ErrorCode::NotAuthorized)
    }
}

/// Each channel grows its pools to observed concurrency and reuses workers between requests.
struct RequestPool {
    sender: std::sync::mpsc::SyncSender<Request>,
    receiver: Arc<Mutex<std::sync::mpsc::Receiver<Request>>>,
    outstanding: Arc<AtomicUsize>,
    workers: usize,
    max_workers: usize,
    capacity: usize,
    name: &'static str,
}

impl RequestPool {
    fn new(name: &'static str, max_workers: usize, queue_slots: usize) -> Self {
        let capacity = max_workers + queue_slots;
        let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
        Self {
            sender,
            receiver: Arc::new(Mutex::new(receiver)),
            outstanding: Arc::default(),
            workers: 0,
            max_workers,
            capacity,
            name,
        }
    }

    fn submit<'scope, 'env>(
        &mut self,
        scope: &'scope std::thread::Scope<'scope, 'env>,
        request: Request,
        reply: impl Fn(u64, &Response) + Send + 'scope,
        handle: impl Fn(&Request) -> Response + Send + 'scope,
    ) -> Result<(), u64> {
        let id = request.id;
        let active = self.outstanding.fetch_add(1, Ordering::SeqCst);
        if active >= self.capacity {
            self.outstanding.fetch_sub(1, Ordering::SeqCst);
            return Err(id);
        }
        if active >= self.workers && self.workers < self.max_workers {
            let receiver = self.receiver.clone();
            let outstanding = self.outstanding.clone();
            if std::thread::Builder::new()
                .name(self.name.into())
                .spawn_scoped(scope, move || loop {
                    let request = receiver.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok(request) = request else { break };
                    let _slot = RequestSlot {
                        active: &outstanding,
                    };
                    let response =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(&request)))
                            .unwrap_or_else(|_| internal(request.id));
                    reply(request.id, &response);
                })
                .is_err()
            {
                self.outstanding.fetch_sub(1, Ordering::SeqCst);
                return Err(id);
            }
            self.workers += 1;
        }
        self.sender.try_send(request).map_err(|_| {
            self.outstanding.fetch_sub(1, Ordering::SeqCst);
            id
        })
    }
}

pub(super) fn serve(
    stream: UnixStream,
    shared: &Shared,
    context: HostChannel,
    stopping: &std::sync::atomic::AtomicBool,
) {
    serve_with_dispatch(stream, shared, &context, stopping, |request| {
        dispatch(
            request,
            shared,
            &context,
            &authority::Live {
                shared,
                revocations: &context._revocations,
            },
        )
    });
}

fn serve_with_dispatch(
    stream: UnixStream,
    shared: &Shared,
    context: &HostChannel,
    stopping: &std::sync::atomic::AtomicBool,
    answer: impl Fn(&Request) -> Response + Sync,
) {
    let Ok(out) = stream.try_clone() else { return };
    let out = Mutex::new(out);
    let reply = |id, response: &Response| {
        send(&out, id, response, Timing::default());
    };
    let channel_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held_waits = Held::default();
    std::thread::scope(|scope| {
        let mut ordinary = RequestPool::new("org-host-rpc", 4, 8);
        let mut polls = RequestPool::new("org-host-events-poll", MAX_HELD_EVENT_POLLS, 0);
        let _cancel_waits = CancelOnDrop(&held_waits);
        let mut reader = org_socket::Ticked::new(stream, || stopping.load(Ordering::SeqCst));
        let mut negotiated = false;
        while let Ok(Some(request)) = frame::read_message::<Request>(&mut reader) {
            let (response, close) = if !negotiated && !request.is::<Hello>() {
                (refuse(request.id, ErrorCode::UnsupportedVersion), true)
            } else if request.is::<Hello>() {
                match request.params::<Hello>() {
                    Ok(params) if params.api_range().contains(2) => {
                        negotiated = true;
                        (
                            Response::ok::<Hello>(request.id, &context.hello)
                                .unwrap_or_else(|_| internal(request.id)),
                            false,
                        )
                    }
                    Ok(_) => (refuse(request.id, ErrorCode::UnsupportedVersion), true),
                    Err(_) => (refuse(request.id, ErrorCode::InvalidRequest), false),
                }
            } else {
                let result = if is_blocking_events_poll(&request) {
                    polls.submit(scope, request, reply, |request| {
                        answer_held_poll(request, shared, context, &channel_stop, &held_waits)
                    })
                } else {
                    ordinary.submit(scope, request, reply, &answer)
                };
                match result {
                    Ok(()) => continue,
                    Err(id) => {
                        let busy = Response::error(
                            id,
                            ApiError::new(ErrorCode::Unavailable, "the office is busy"),
                        );
                        if !send(&out, id, &busy, Timing::default()) {
                            break;
                        }
                        continue;
                    }
                }
            };
            if !send(&out, request.id, &response, Timing::default()) || close {
                break;
            }
        }
        // Wake and drain all held event-poll and `msg.wait` threads cleanly before exiting the scope.
        channel_stop.store(true, Ordering::SeqCst);
        held_waits.cancel_all();
    });
}
fn dispatch(
    request: &Request,
    shared: &Shared,
    context: &HostChannel,
    checks: &impl authority::Checks,
) -> Response {
    if matches!(request.method.as_str(), "msg.bind" | "status.set") {
        return refuse(request.id, ErrorCode::InvalidRequest);
    }
    let Some(office) = shared.hello.office.as_ref() else {
        return refuse(request.id, ErrorCode::NotAuthorized);
    };
    let owner =
        match authority::authorize_request(request, &context._channel_id, &office.office, checks) {
            Ok(owner) => owner,
            Err(refusal) => return refuse_auth(request.id, refusal),
        };
    match allowed(request) {
        HostPolicy::Serve => {}
        HostPolicy::Unserved => {
            return Response::error(
                request.id,
                ApiError::new(
                    ErrorCode::UnknownMethod,
                    format!("this office does not know `{}`", request.method),
                ),
            );
        }
        _ => return refuse(request.id, ErrorCode::NotAuthorized),
    }
    if request.is::<org_proto::msg::MsgWait>() {
        let held_waits = Held::default();
        let stop = std::sync::atomic::AtomicBool::new(false);
        return finish_host_msg_wait(shared, &owner, &stop, &held_waits, request);
    }
    // This value lives for this call only. Host channels never acquire a binding.
    let response = super::answer(
        request,
        shared,
        &mut Binding::Member {
            id: owner,
            via_grant: true,
        },
    );
    // Inbox may recheck live ownership after authorization; keep that refusal opaque too.
    if request.is::<org_proto::inbox::InboxList>()
        && matches!(&response.outcome, org_proto::Outcome::Error(error) if error.code == ErrorCode::NotAuthorized)
    {
        return refuse(request.id, ErrorCode::NotAuthorized);
    }
    response
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum HostPolicy {
    Serve,
    Unserved,
    Refuse,
    Hello,
    InvalidRequest,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    method: String,
    policy: HostPolicy,
}
fn operations() -> &'static [Operation] {
    static OPERATIONS: std::sync::OnceLock<Vec<Operation>> = std::sync::OnceLock::new();
    OPERATIONS.get_or_init(|| {
        serde_json::from_str(include_str!("host/operations.json"))
            .expect("the checked-in host operation policy is valid")
    })
}
fn allowed(request: &Request) -> HostPolicy {
    operations()
        .iter()
        .find(|row| row.method == request.method)
        .map_or(HostPolicy::Refuse, |row| row.policy)
}

fn refuse(id: u64, code: ErrorCode) -> Response {
    Response::error(id, ApiError::new(code, "request refused on host channel"))
}

fn refuse_auth(id: u64, refusal: authority::AuthRefusal) -> Response {
    match refusal {
        authority::AuthRefusal::Opaque(code) => refuse(id, code),
        authority::AuthRefusal::Detailed(error) => Response::error(id, error),
    }
}

#[cfg(test)]
pub(crate) fn serve_host_channel_for_test(
    stream: UnixStream,
    shared: &Shared,
    channel_id: &str,
    stopping: &std::sync::atomic::AtomicBool,
) {
    let mut hello = HelloResult::host("test", "This computer");
    hello.api_version = 2;
    let ctx = HostChannel {
        _channel_id: channel_id.to_owned(),
        _kind: org_office_launch::ChannelKind::Local,
        hello,
        _revocations: Arc::default(),
    };
    serve(stream, shared, ctx, stopping);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn ordinary_rpc_can_finish_while_an_earlier_rpc_is_blocked() {
    use serde_json::{json, Value};
    use std::{io::BufReader, sync::mpsc, time::Duration};

    let (socket, peer) = UnixStream::pair().unwrap();
    let timeout = Duration::from_secs(5);
    peer.set_read_timeout(Some(timeout)).unwrap();
    let (entered, started) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let shared = super::tests::shared(std::path::Path::new("unused-office.sock"));
            serve_with_dispatch(
                socket,
                &shared,
                &HostChannel {
                    _channel_id: String::new(),
                    _kind: org_office_launch::ChannelKind::Local,
                    hello: HelloResult::host("test", "office"),
                    _revocations: Arc::default(),
                },
                &Default::default(),
                |request| {
                    if request.id == 2 {
                        entered.send(()).unwrap();
                        wait.lock().unwrap().recv_timeout(timeout).unwrap();
                    }
                    refuse(request.id, ErrorCode::InvalidRequest)
                },
            );
        });
        let mut peer = BufReader::new(peer);
        frame::write_message(
            peer.get_mut(),
            &json!({"id":1,"method":"hello","params":{"api":{"min":2,"max":2}}}),
        )
        .unwrap();
        frame::read_message::<Value>(&mut peer).unwrap().unwrap();
        for id in [2, 3] {
            frame::write_message(
                peer.get_mut(),
                &json!({"id":id,"method":"tasks.list","params":{}}),
            )
            .unwrap();
            if id == 2 {
                started.recv_timeout(timeout).unwrap();
            }
        }
        assert_eq!(
            frame::read_message::<Value>(&mut peer).unwrap().unwrap()["id"],
            3
        );
        release.send(()).unwrap();
        assert_eq!(
            frame::read_message::<Value>(&mut peer).unwrap().unwrap()["id"],
            2
        );
    });
}
