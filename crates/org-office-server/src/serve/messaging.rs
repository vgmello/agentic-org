//! Messaging and chat dispatch: held `msg.wait` calls, waiting-message hints, and chat overrides.

use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::msg_calls;
use org_mailbox::cancellation_pair;
use org_proto::{ApiError, ErrorCode, Request, Response};

use super::auth::Binding;
use super::held::{Control, Place};
use super::shared::{live_owner, Shared};
use super::wire::{internal, send, snapshot_unavailable_response};

pub(super) fn handle_msg_wait_request<'scope, 'env>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    request: &Request,
    binding: &Binding,
    shared: &'env Shared,
    out: &'env Mutex<UnixStream>,
    control: &'env Control,
) -> bool {
    let held = &control.held;
    if let Some(unavailable) = snapshot_unavailable_response(shared, request.id) {
        return send(out, request.id, &unavailable, shared.timing);
    }
    let Some(mailbox) = &shared.ports.mailbox else {
        return send(
            out,
            request.id,
            &msg_calls::unsupported(request.id),
            shared.timing,
        );
    };
    let wait = match msg_calls::begin_wait(request, binding.member()) {
        Ok(wait) => wait,
        Err(refusal) => return send(out, request.id, &refusal, shared.timing),
    };
    let (cancel, cancellation) = cancellation_pair();
    let Some(number) = held.start(cancel) else {
        let busy = Response::error(
            request.id,
            ApiError::new(
                ErrorCode::Unavailable,
                "too many calls are held on this connection",
            ),
        );
        return send(out, request.id, &busy, shared.timing);
    };
    // The watcher sets `revoked` before it cancels, so a wait that began
    // after its cancel still finds the flag and ends at once.
    if control.revoked.load(Ordering::SeqCst) {
        held.cancel_all();
    }
    let timing = shared.timing;
    let id = request.id;
    let started = std::thread::Builder::new()
        .name("org-office-wait".into())
        .spawn_scoped(scope, move || {
            let _place = Place(held, number);
            // A panic in the mailbox answers this call alone.
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                msg_calls::finish_wait(id, mailbox, wait, &cancellation)
            }))
            .unwrap_or_else(|_| internal(id));
            send(out, id, &answer, timing);
        });
    if started.is_err() {
        held.finish(number);
        let busy = Response::error(
            request.id,
            ApiError::new(ErrorCode::Unavailable, "the office is busy"),
        );
        return send(out, request.id, &busy, timing);
    }
    true
}

/// After a successful `msg.read` / `msg.done`, drops the member's queued wakes for that message
/// so `meta.waiting_messages` agrees with the inbox (`T-A289`).
pub(super) fn note_message_seen(
    shared: &Shared,
    binding: &Binding,
    request: &Request,
    response: &Response,
) {
    let (Some(member), Some(seen)) = (binding.member(), &shared.ports.on_message_seen) else {
        return;
    };
    if binding.via_grant() {
        return;
    }
    let org_proto::Outcome::Result(value) = &response.outcome else {
        return;
    };
    let id = if request.is::<org_proto::msg::MsgRead>() {
        value.pointer("/message/header/id")
    } else if request.is::<org_proto::msg::MsgDone>() {
        value.get("id")
    } else {
        None
    };
    if let Some(id) = id.and_then(|v| v.as_str()) {
        seen(member, id);
    }
}

pub(super) fn attach_waiting_messages_hint(
    shared: &Shared,
    binding: &Binding,
    cached: &mut Option<(String, Arc<std::sync::atomic::AtomicU32>)>,
    response: &mut Response,
) {
    if binding.via_grant() || !matches!(response.outcome, org_proto::Outcome::Result(_)) {
        return;
    }
    let (Some(member), Some(lookup)) = (binding.member(), &shared.ports.waiting_messages_counter)
    else {
        return;
    };
    // The Chief of Staff's count spans every caller's messages to her: never a side channel
    // into how many another member sent (`TASK-80.1`).
    if shared
        .ports
        .delegation
        .as_deref()
        .is_some_and(|port| port.is_chief_of_staff(member))
    {
        return;
    }
    let count = match cached {
        Some((id, counter)) if id == member => counter.load(Ordering::Relaxed),
        _ => {
            let counter = lookup(member);
            let n = counter.load(Ordering::Relaxed);
            *cached = Some((member.to_owned(), counter));
            n
        }
    };
    if count > 0 {
        response.waiting_messages = Some(count);
    }
}

fn is_self_msg_send(request: &Request, shared: &Shared, binding: &Binding) -> bool {
    let (Some(member), Ok(params)) = (
        binding.member(),
        request.params::<org_proto::msg::MsgSend>(),
    ) else {
        return false;
    };
    let to = org_office::directory::trim_address(&params.to);
    if to == member {
        return true;
    }
    shared
        .ports
        .directory
        .resolve_member(to)
        .ok()
        .flatten()
        .is_some_and(|(resolved, _)| resolved.id == member)
}

/// Keeps self-addressed `msg.send` wire validation aligned with `ChatService::handle_msg_send`
/// whenever a live office chat port is active.
fn validate_chat_backed_msg_send(
    request: &Request,
    shared: &Shared,
    binding: &Binding,
) -> Option<Response> {
    if shared.ports.chat.is_none()
        || binding.member().is_none()
        || !request.is::<org_proto::msg::MsgSend>()
    {
        return None;
    }
    let Ok(params) = request.params::<org_proto::msg::MsgSend>() else {
        return None;
    };
    if !org_proto::is_uuid_v7(&params.id) {
        return Some(Response::error(
            request.id,
            ApiError::new(
                ErrorCode::InvalidRequest,
                "message id must be a canonical lowercase UUIDv7",
            ),
        ));
    }
    if params.kind == "announcement" {
        return Some(Response::error(
            request.id,
            ApiError::new(
                ErrorCode::InvalidRequest,
                "announcement messages require chat.send with reason",
            ),
        ));
    }
    None
}

fn try_chat_override(request: &Request, shared: &Shared, binding: &Binding) -> Option<Response> {
    let Some(chat) = &shared.ports.chat else {
        return None;
    };
    // `msg.send` to another member (or naming files) goes through `ChatService` so it wakes
    // recipient agents, binds files (`TASK-98.2`), and relays across offices (`TASK-333.90`).
    // Plain self-sends stay on the bare mailbox, which records self-addressed notes in inbox.
    let chat_msg_send = request.is::<org_proto::msg::MsgSend>()
        && (request
            .params::<org_proto::msg::MsgSend>()
            .is_ok_and(|params| !params.attachment_ids.is_empty())
            || !is_self_msg_send(request, shared, binding));
    if request.is::<org_proto::msg::MsgDone>()
        || request.is::<org_proto::msg::MsgReply>()
        || chat_msg_send
    {
        return chat(
            binding.member(),
            binding.via_grant(),
            &shared.stopping,
            request,
        );
    }
    None
}

fn check_hr_message_guard(
    request: &Request,
    shared: &Shared,
    binding: &Binding,
) -> Option<Response> {
    if !request.is::<org_proto::msg::MsgSend>() {
        return None;
    }
    let (Some(guard), Some(member)) = (&shared.ports.hr_message_guard, binding.member()) else {
        return None;
    };
    let Ok(params) = request.params::<org_proto::msg::MsgSend>() else {
        return None;
    };
    match guard(member, &params.to) {
        Ok(Ok(())) => None,
        Ok(Err(refusal)) => Some(Response::error(request.id, refusal)),
        Err(_) => Some(internal(request.id)),
    }
}

pub(super) fn answer_message(
    request: &Request,
    shared: &Shared,
    binding: &Binding,
) -> Option<Response> {
    if crate::chat_calls::is_chat_method(request) {
        return Some(match &shared.ports.chat {
            Some(chat) => chat(
                binding.member(),
                binding.via_grant(),
                &shared.stopping,
                request,
            )
            .unwrap_or_else(|| msg_calls::unsupported(request.id)),
            None => msg_calls::unsupported(request.id),
        });
    }
    if !msg_calls::is_mailbox_call(request) {
        return None;
    }
    // Check satellite initial-snapshot readiness before HR guards or chat overrides so a
    // satellite awaiting HQ state returns retryable `Conflict`/`Unavailable`, not `NotAuthorized`.
    if let Some(unavailable) = snapshot_unavailable_response(shared, request.id) {
        return Some(unavailable);
    }
    // When `ports.chat` is active, `ChatService` handles `msg.done`, `msg.reply`, and `msg.send`
    // to another member or with files (enforcing `check_hr_message_allowed` once inside
    // `send_now`); self-sends and `ports.chat == None` fall through to the host guard and mailbox.
    if let Some(resp) = try_chat_override(request, shared, binding) {
        return Some(resp);
    }
    if let Some(resp) = validate_chat_backed_msg_send(request, shared, binding) {
        return Some(resp);
    }
    if let Some(resp) = check_hr_message_guard(request, shared, binding) {
        return Some(resp);
    }
    let is_owner = binding.via_grant()
        && match live_owner(shared, binding) {
            Ok(is_owner) => is_owner,
            Err(_) => return Some(internal(request.id)),
        };
    msg_calls::answer(
        request,
        shared.ports.mailbox.as_deref(),
        binding.member(),
        is_owner,
    )
}
