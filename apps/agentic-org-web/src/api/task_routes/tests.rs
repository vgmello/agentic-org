//! Task route parsing and refusal mapping (`TASK-77`, `TASK-105`, `TASK-88`).

use super::*;
use serde_json::Value;

#[test]
fn task_list_query_parses_multi_labels_sort_and_rejects_unknown_params() {
    let p = parse_list_query(Some(
        "type=bug&status=in_progress&labels=backend,security&label=p0&label_match=any&sort=order&q=auth+token&limit=25",
    ))
    .ok()
    .expect("valid query");
    assert_eq!(p.task_type.as_deref(), Some("bug"));
    assert_eq!(p.status, Some(TaskStatus::InProgress));
    assert_eq!(p.labels, vec!["backend", "security", "p0"]);
    assert_eq!(p.label_match, LabelMatchMode::Any);
    assert_eq!(p.sort, TaskSortMode::Order);
    assert_eq!(p.query.as_deref(), Some("auth token"));
    assert_eq!(p.limit, Some(25));

    assert!(parse_list_query(Some("unknown=1")).is_err());
    assert!(parse_list_query(Some("status=bogus")).is_err());
    assert!(parse_list_query(Some("sort=random")).is_err());

    // `TASK-105`: the lifecycle scope and the done-since instant pass through.
    let board = parse_list_query(Some(
        "status_scope=open&done_since=2026-11-20T00%3A00%3A00Z&project_id=p",
    ))
    .ok()
    .expect("valid board query");
    assert_eq!(board.status_scope, Some(TaskStatusScope::Open));
    assert_eq!(board.done_since.as_deref(), Some("2026-11-20T00:00:00Z"));
    assert_eq!(board.project_id.as_deref(), Some("p"));
    assert_eq!(parse_list_query(None).ok().unwrap().status_scope, None);
    assert!(parse_list_query(Some("status_scope=recent")).is_err());
    assert!(parse_list_query(Some("status_scope=Open")).is_err());
    assert!(parse_list_query(Some("done_since=yesterday")).is_err());
    assert!(parse_list_query(Some("done_since=2026-11-20")).is_err());

    // `TASK-84`: `ready` and `dependency_blocked` strict boolean parsing & contradiction check.
    let ready_q = parse_list_query(Some("status_scope=open&ready=true&offset=10"))
        .ok()
        .expect("valid ready query");
    assert!(ready_q.ready);
    assert!(!ready_q.dependency_blocked);
    assert_eq!(ready_q.offset, Some(10));
    let dep_q = parse_list_query(Some("dependency_blocked=1"))
        .ok()
        .expect("valid dep blocked query");
    assert!(dep_q.dependency_blocked);
    assert!(!dep_q.ready);
    assert!(parse_list_query(Some("ready=maybe")).is_err());
    assert!(parse_list_query(Some("dependency_blocked=yes")).is_err());
    assert!(parse_list_query(Some("ready=true&dependency_blocked=true")).is_err());

    // `TASK-84`: history filtering query params.
    let hist = parse_history_query("T-A1", Some("event_type=status_changed&blocks_only=true"))
        .ok()
        .expect("valid history query");
    assert_eq!(hist.event_type.as_deref(), Some("status_changed"));
    assert!(hist.blocks_only);
    assert!(parse_history_query("T-A1", Some("event_type=")).is_err());
    assert!(parse_history_query("T-A1", Some("blocks_only=maybe")).is_err());
    assert!(parse_history_query("T-A1", Some("event_type=created&blocks_only=true")).is_err());

    // `TASK-84`: transition payload accepts reason, blocked_reason, and waiting_on_owner.
    let auth = CallerAuth::LocalAuthless;
    let tr_body = br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000ad","task":"T-A1","expected_revision":2,"status":"blocked","reason":"Waiting on owner approval","waiting_on_owner":true}"#;
    assert!(prepare(TaskRoute::Transition(auth, org()), tr_body).is_ok());

    let lp = parse_labels_query(Some("q=sec"))
        .ok()
        .expect("valid labels query");
    assert_eq!(lp.query.as_deref(), Some("sec"));
    assert!(parse_labels_query(Some("bad=1")).is_err());

    // UTF-8 percent-decoding + malformed escape rejection + reserved action guard.
    let utf8 = parse_list_query(Some("q=caf%C3%A9"))
        .ok()
        .expect("valid utf8 query");
    assert_eq!(utf8.query.as_deref(), Some("café"));
    assert!(parse_list_query(Some("q=%ZZ")).is_err());
    assert!(parse_list_query(Some("q=%2")).is_err());
    assert!(is_reserved_task_action("update"));
    assert!(is_reserved_task_action("notes"));
    assert!(!is_reserved_task_action("T-A1"));
}

#[test]
fn task_query_rejects_duplicate_scalars_and_ready_with_done_since() {
    // Repeatable label filters remain repeatable.
    let multi_label = parse_list_query(Some("label=a&label=b&labels=c,d&labels=e"))
        .ok()
        .expect("repeatable labels allowed");
    assert_eq!(multi_label.labels, vec!["a", "b", "c", "d", "e"]);

    // Duplicate scalar query parameters fail closed with 400.
    for dup in [
        "ready=true&ready=false",
        "dependency_blocked=true&dependency_blocked=false",
        "done_since=2026-11-20T00%3A00%3A00Z&done_since=2026-11-21T00%3A00%3A00Z",
        "status=todo&status=blocked",
        "status_scope=open&status_scope=all",
        "sort=order&sort=number",
        "limit=10&limit=20",
        "offset=0&offset=5",
        "type=bug&type=task",
        "project_id=p1&project_id=p2",
        "team_id=t1&team_id=t2",
        "assignee_id=a1&assignee_id=a2",
        "label_match=all&label_match=any",
        "q=foo&q=bar",
        "query=foo&query=bar",
        "q=foo&query=bar",
        "waiting_on_owner=true&waiting_on_owner=false",
        "cursor=1&cursor=2",
    ] {
        let err = parse_list_query(Some(dup)).expect_err(dup);
        assert_eq!(status_of(&err), StatusCode::BAD_REQUEST, "{dup}");
    }

    // Contradictory `ready=true` with `done_since` fails closed with 400; `ready=false` is fine.
    let conflict = parse_list_query(Some("ready=true&done_since=2026-11-20T00%3A00%3A00Z"))
        .expect_err("ready=true + done_since refused");
    assert_eq!(status_of(&conflict), StatusCode::BAD_REQUEST);
    let ok = parse_list_query(Some("ready=false&done_since=2026-11-20T00%3A00%3A00Z"))
        .ok()
        .expect("ready=false + done_since allowed");
    assert!(!ok.ready);
    assert_eq!(ok.done_since.as_deref(), Some("2026-11-20T00:00:00Z"));

    // Duplicate scalars on history and labels routes also fail closed with 400.
    for dup in [
        "event_type=created&event_type=status_changed",
        "blocks_only=true&blocks_only=false",
    ] {
        let err = parse_history_query("T-A1", Some(dup)).expect_err(dup);
        assert_eq!(status_of(&err), StatusCode::BAD_REQUEST, "{dup}");
    }
    for dup in ["q=a&q=b", "query=a&query=b", "q=a&query=b"] {
        let err = parse_labels_query(Some(dup)).expect_err(dup);
        assert_eq!(status_of(&err), StatusCode::BAD_REQUEST, "{dup}");
    }
}

fn org() -> String {
    "0193a5c0-0000-7000-8000-000000000001".to_owned()
}

fn status_of(reply: &ApiReply) -> StatusCode {
    reply.status()
}

#[test]
fn checklist_incomplete_is_a_conflict_that_keeps_its_code_and_message() {
    let refused = org_proto::ApiError::new(
        org_proto::ErrorCode::ChecklistIncomplete,
        "required checklist steps are not done: [dod] Tests pass",
    );
    let reply = map_office_failure(OfficeFailure::Refused(refused));
    assert_eq!(status_of(&reply), StatusCode::CONFLICT);
    let body: Value = serde_json::from_slice(reply.body_bytes()).unwrap();
    assert_eq!(body["error"]["code"], "checklist_incomplete");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Tests pass"));
    // Its neighbours keep their classes.
    let stale = map_office_failure(OfficeFailure::Refused(org_proto::ApiError::new(
        org_proto::ErrorCode::Conflict,
        "stale",
    )));
    assert_eq!(status_of(&stale), StatusCode::CONFLICT);
    let denied = map_office_failure(OfficeFailure::Refused(org_proto::ApiError::new(
        org_proto::ErrorCode::NotAuthorized,
        "only the owner",
    )));
    assert_eq!(status_of(&denied), StatusCode::FORBIDDEN);
}

#[test]
fn final_summary_and_default_dod_payloads_decode_strictly() {
    let auth = CallerAuth::LocalAuthless;
    let summary = br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000aa","task":"T-A1","expected_revision":3,"final_summary":"Shipped"}"#;
    assert!(prepare(TaskRoute::FinalSummary(auth, org()), summary).is_ok());
    // The summary is required, and the body is JSON.
    let missing = br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000aa","task":"T-A1","expected_revision":3}"#;
    assert!(prepare(TaskRoute::FinalSummary(auth, org()), missing).is_err());
    assert!(prepare(TaskRoute::FinalSummary(auth, org()), b"not json").is_err());

    // Reading the organization's default takes no body.
    assert!(prepare(TaskRoute::DefaultDod(auth, org()), b"").is_ok());
    assert!(prepare(TaskRoute::DefaultDod(auth, org()), b"{}").is_err());

    let set = br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000ab","expected_revision":1,"default_dod":["Tests pass"]}"#;
    assert!(prepare(TaskRoute::SetDefaultDod(auth, org()), set).is_ok());
    let clear = br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000ab","expected_revision":1}"#;
    assert!(prepare(TaskRoute::SetDefaultDod(auth, org()), clear).is_ok());
    assert!(prepare(TaskRoute::SetDefaultDod(auth, org()), b"[]").is_err());

    let project = br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000ac","project":"P-1","expected_revision":2,"default_dod":[]}"#;
    assert!(prepare(TaskRoute::SetProjectDefaultDod(auth, org()), project).is_ok());
    let no_project =
        br#"{"command_id":"0193a5c0-0000-7000-8000-0000000000ac","expected_revision":2}"#;
    assert!(prepare(TaskRoute::SetProjectDefaultDod(auth, org()), no_project).is_err());

    // The new action name is reserved, so it never reads as a task reference.
    assert!(is_reserved_task_action("final-summary"));
}

#[test]
fn stale_revision_conflict_surfaces_structured_conflict_on_http_409() {
    use org_proto::{ApiError, ConflictDetail, ConflictEvent, ConflictSummary};

    let detail = ConflictDetail {
        expected_revision: 4,
        current_revision: 6,
        changed_sections: vec!["title".into(), "checklist".into()],
        events_since: vec![ConflictEvent {
            revision: 5,
            occurred_at: Some("2026-11-27T10:00:00.000Z".into()),
            actor_kind: "employee".into(),
            actor_id: Some("0193a5c0-0000-7000-8000-000000000001".into()),
            change: serde_json::json!({"type": "task_updated", "fields": ["title"]}),
        }],
        events_truncated: false,
        omitted_events: 0,
        reread_recommended: false,
        current_summary: Some(ConflictSummary {
            key: Some("T-A1".into()),
            title: "Current title".into(),
            status: "in_progress".into(),
            priority: "high".into(),
            assignee_id: None,
            assigned_team_id: None,
            checklist_total: 2,
            checklist_done: 1,
            ac_total: 1,
            ac_done: 1,
            dod_total: 1,
            dod_done: 0,
            work_steps_total: 0,
            work_steps_done: 0,
            comment_count: 0,
            watcher_count: 1,
        }),
    };
    let reply = map_office_failure(OfficeFailure::Refused(ApiError::conflict(
        "revision conflict: expected 4, current is 6",
        detail,
    )));
    assert_eq!(status_of(&reply), StatusCode::CONFLICT);
    let body: Value = serde_json::from_slice(reply.body_bytes()).unwrap();
    assert_eq!(body["error"]["code"], "conflict");
    assert_eq!(body["error"]["conflict"]["expected_revision"], 4);
    assert_eq!(body["error"]["conflict"]["current_revision"], 6);
    assert_eq!(body["error"]["conflict"]["changed_sections"][0], "title");
    assert_eq!(body["error"]["conflict"]["events_since"][0]["revision"], 5);
    assert_eq!(body["error"]["conflict"]["events_truncated"], false);
    assert_eq!(body["error"]["conflict"]["omitted_events"], 0);
    assert_eq!(body["error"]["conflict"]["reread_recommended"], false);
    assert_eq!(
        body["error"]["conflict"]["current_summary"]["title"],
        "Current title"
    );
}

#[test]
fn task_attachment_refusal_exposes_only_the_receipt_ordered_wire_shape_on_create_and_comment() {
    let source = org();
    let request = serde_json::json!({ "attachment_ids": [&source] });
    let mut missing = org_proto::ApiError::new(org_proto::ErrorCode::NotFound, "internal text")
        .with_hint(&source);
    missing.field = Some("attachment_ids".into());
    missing.rule = Some("attachment_source_unavailable".into());
    for method in ["tasks.create", "tasks.comment"] {
        let reply = task_attachment_refusal(method, &request, &missing).unwrap();
        assert_eq!(status_of(&reply), StatusCode::NOT_FOUND);
        let body: Value = serde_json::from_slice(reply.body_bytes()).unwrap();
        assert_eq!(body["error"]["code"], "not_found");
        assert_eq!(body["error"]["message"], "Attachment unavailable.");
        assert_eq!(body["error"]["hint"], source);
        assert_eq!(body["error"]["field"], "attachment_ids");
        assert_eq!(body["error"]["rule"], "attachment_source_unavailable");
    }
    assert!(task_attachment_refusal("tasks.update", &request, &missing).is_none());
    let unsent = missing
        .clone()
        .with_hint("0193a5c0-0000-7000-8000-000000000002");
    for method in ["tasks.create", "tasks.comment"] {
        assert!(task_attachment_refusal(method, &request, &unsent).is_none());
    }
    let reply = map_office_failure(OfficeFailure::Refused(unsent));
    assert_eq!(status_of(&reply), StatusCode::NOT_FOUND);
    let body: Value = serde_json::from_slice(reply.body_bytes()).unwrap();
    assert_eq!(body["error"]["message"], "Not found.");
    assert!(body["error"]["hint"].is_null());
    assert!(
        task_attachment_refusal("tasks.create", &request, &missing.with_hint("not an ID"))
            .is_none()
    );
    let generic = org_proto::ApiError::new(org_proto::ErrorCode::NotFound, "Private task");
    assert!(task_attachment_refusal("tasks.comment", &request, &generic).is_none());
    let reply = map_office_failure(OfficeFailure::Refused(generic));
    let body: Value = serde_json::from_slice(reply.body_bytes()).unwrap();
    assert_eq!(body["error"]["message"], "Not found.");
    assert!(body["error"]["hint"].is_null());
}
