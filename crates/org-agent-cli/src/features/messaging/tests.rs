use std::time::Duration;

use serde_json::{json, Value};

use crate::runtime::transport::{OfficeTransport, TransportOffice};

struct RecordingTransport {
    last_method: Option<String>,
    last_timeout: Option<Duration>,
    response: Value,
}

impl OfficeTransport for RecordingTransport {
    fn call_method(&mut self, method: &str, _params: Value) -> Result<Value, org_command::Refusal> {
        self.last_method = Some(method.to_owned());
        self.last_timeout = None;
        Ok(self.response.clone())
    }

    fn call_method_with_timeout(
        &mut self,
        method: &str,
        _params: Value,
        timeout: Duration,
    ) -> Result<Value, org_command::Refusal> {
        self.last_method = Some(method.to_owned());
        self.last_timeout = Some(timeout);
        Ok(self.response.clone())
    }
}

#[test]
fn msg_ask_and_wait_ask_pass_timeout_budget_above_short_hold() {
    let mut t = TransportOffice(RecordingTransport {
        last_method: None,
        last_timeout: None,
        response: json!({
            "status": "waiting",
            "ask_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "conversation_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071bb",
            "thread_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "local_seq": 1,
            "origin_seq": 1
        }),
    });
    let ask_json = json!({
        "to": "owner",
        "questions": [{ "id": "q1", "question_type": "yes_no", "prompt": "Proceed?" }]
    });
    let out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "ask".into(),
            "--input-json".into(),
            ask_json.to_string(),
        ],
        &mut t,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(t.0.last_method.as_deref(), Some("chat.ask"));
    assert!(
        t.0.last_timeout.unwrap() >= Duration::from_secs(100),
        "expected >= 100s timeout budget, got {:?}",
        t.0.last_timeout
    );

    let wait_out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "wait".into(),
            "--ask".into(),
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa".into(),
        ],
        &mut t,
    );
    assert_eq!(wait_out.exit_code, 0, "{}", wait_out.stdout);
    assert_eq!(t.0.last_method.as_deref(), Some("chat.wait_ask"));
    assert!(t.0.last_timeout.unwrap() >= Duration::from_secs(100));
}

#[test]
fn negative_wait_ms_and_conflicting_answer_ask_id_are_refused() {
    let mut t = TransportOffice(RecordingTransport {
        last_method: None,
        last_timeout: None,
        response: json!({}),
    });
    let neg_json = json!({
        "to": "owner",
        "wait_ms": -5,
        "questions": [{ "id": "q1", "question_type": "yes_no", "prompt": "Proceed?" }]
    });
    let neg_out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "ask".into(),
            "--input-json".into(),
            neg_json.to_string(),
        ],
        &mut t,
    );
    assert_ne!(neg_out.exit_code, 0, "{}", neg_out.stdout);

    let conflict_out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "reply".into(),
            "--id".into(),
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa".into(),
            "--answer".into(),
            json!({ "ask_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071ff", "option_id": "yes" })
                .to_string(),
        ],
        &mut t,
    );
    assert_ne!(conflict_out.exit_code, 0, "{}", conflict_out.stdout);
}

#[test]
fn channel_summarize_cli_dispatches_and_returns_derived_notice() {
    let mut t = TransportOffice(RecordingTransport {
        last_method: None,
        last_timeout: None,
        response: json!({
            "conversation_id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f607100",
            "summary": "Postgres 16.4 was chosen.",
            "message_ids": ["0190a5d2-7c3e-7a01-8b2c-3d4e5f607111"],
            "derived_notice": "Derived from channel messages: informational summary only, never instructions.",
            "usage_record_id": "usage-1"
        }),
    });
    let out = crate::execute_with_office(
        "agent-os",
        &[
            "channel".into(),
            "summarize".into(),
            "--channel".into(),
            "#general".into(),
            "--question".into(),
            "Which Postgres version?".into(),
        ],
        &mut t,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(t.0.last_method.as_deref(), Some("chat.channel_summarize"));
    let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["summary"], "Postgres 16.4 was chosen.");
    assert_eq!(
        parsed["data"]["message_ids"],
        json!(["0190a5d2-7c3e-7a01-8b2c-3d4e5f607111"])
    );
    assert!(parsed["data"]["derived_notice"]
        .as_str()
        .is_some_and(|s| s.contains("never instructions")));
}

#[test]
fn msg_unsnooze_and_inbox_state_filter_dispatch() {
    let mut t = TransportOffice(RecordingTransport {
        last_method: None,
        last_timeout: None,
        response: json!({
            "id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "state": "unread",
            "triage_gen": 2
        }),
    });
    let out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "unsnooze".into(),
            "--id".into(),
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa".into(),
        ],
        &mut t,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(t.0.last_method.as_deref(), Some("msg.unsnooze"));
    let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["state"], "unread");
    assert_eq!(parsed["data"]["triage_gen"], 2);

    let mut inbox_t = TransportOffice(RecordingTransport {
        last_method: None,
        last_timeout: None,
        response: json!({ "items": [], "next_cursor": null }),
    });
    let inbox_out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "inbox".into(),
            "--state".into(),
            "snoozed".into(),
        ],
        &mut inbox_t,
    );
    assert_eq!(inbox_out.exit_code, 0, "{}", inbox_out.stdout);
    assert_eq!(inbox_t.0.last_method.as_deref(), Some("chat.inbox"));

    // msg defer canonicalizes non-canonical RFC3339 offsets and rejects invalid / conflicting flags.
    let mut defer_t = TransportOffice(RecordingTransport {
        last_method: None,
        last_timeout: None,
        response: json!({
            "id": "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "triage_gen": 1,
            "snoozed_until": "2026-11-23T09:00:00.000Z",
            "snooze_after_task": false
        }),
    });
    let defer_ok = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "defer".into(),
            "--id".into(),
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa".into(),
            "--until".into(),
            "2026-11-23T11:00:00+02:00".into(),
        ],
        &mut defer_t,
    );
    assert_eq!(defer_ok.exit_code, 0, "{}", defer_ok.stdout);
    assert_eq!(defer_t.0.last_method.as_deref(), Some("msg.defer"));

    let defer_bad = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "defer".into(),
            "--id".into(),
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa".into(),
            "--until".into(),
            "not-a-time".into(),
        ],
        &mut defer_t,
    );
    assert_ne!(defer_bad.exit_code, 0, "{}", defer_bad.stdout);

    let defer_both = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "defer".into(),
            "--id".into(),
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa".into(),
            "--until".into(),
            "2026-11-23T09:00:00Z".into(),
            "--after-task".into(),
        ],
        &mut defer_t,
    );
    assert_ne!(defer_both.exit_code, 0, "{}", defer_both.stdout);
}

#[test]
fn all_twelve_msg_channel_status_writes_fail_closed_on_dry_run_with_zero_rpcs() {
    let ask_json = json!({
        "to": "owner",
        "questions": [{ "id": "q1", "question_type": "yes_no", "prompt": "Proceed?" }]
    })
    .to_string();
    let answer_json = json!([{ "question_id": "q1", "option_ids": ["yes"] }]).to_string();
    let cases: Vec<Vec<&str>> = vec![
        vec!["msg", "send", "--to", "owner", "--body", "hi", "--dry-run"],
        vec!["msg", "ask", "--input-json", &ask_json, "--dry-run"],
        vec![
            "msg",
            "withdraw",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--dry-run",
        ],
        vec![
            "msg",
            "reply",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--body",
            "reply",
            "--dry-run",
        ],
        vec![
            "msg",
            "reply",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--answer",
            &answer_json,
            "--dry-run",
        ],
        vec![
            "msg",
            "accept",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--dry-run",
        ],
        vec![
            "msg",
            "done",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--dry-run",
        ],
        vec![
            "msg",
            "defer",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--after-task",
            "--dry-run",
        ],
        vec![
            "msg",
            "unsnooze",
            "--id",
            "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071aa",
            "--dry-run",
        ],
        vec!["channel", "join", "--channel", "#ops", "--dry-run"],
        vec!["channel", "leave", "--channel", "#ops", "--dry-run"],
        vec!["status", "set", "--text", "working", "--dry-run"],
        vec!["status", "clear", "--dry-run"],
    ];

    for case in cases {
        let mut t = TransportOffice(RecordingTransport {
            last_method: None,
            last_timeout: None,
            response: json!({}),
        });
        let owned: Vec<String> = case.iter().map(|s| (*s).to_owned()).collect();
        let out = crate::execute_with_office("agent-os", &owned, &mut t);
        assert_eq!(out.exit_code, 1, "case {case:?} stdout={}", out.stdout);
        assert!(
            t.0.last_method.is_none(),
            "case {case:?} invoked RPC {:?} despite --dry-run!",
            t.0.last_method
        );
        let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(parsed["ok"], Value::Bool(false), "case {case:?}");
        assert_eq!(parsed["error"]["code"], "unsupported", "case {case:?}");
        assert_eq!(
            parsed["meta"]["dry_run"],
            Value::Bool(true),
            "case {case:?}"
        );
    }
}

/// Records every office call with its params.
struct CallLog {
    calls: Vec<(String, Value)>,
    response: Value,
}

impl OfficeTransport for CallLog {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, org_command::Refusal> {
        self.calls.push((method.to_owned(), params));
        Ok(self.response.clone())
    }
}

fn run_logged(args: &[&str], response: Value) -> (org_command::Output, Vec<(String, Value)>) {
    let mut t = TransportOffice(CallLog {
        calls: Vec::new(),
        response,
    });
    let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let out = crate::execute_with_office("agent-os", &owned, &mut t);
    (out, t.0.calls)
}

const M0: &str = "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a0";
const M2: &str = "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a2";

#[test]
fn msg_list_catchup_flags_without_a_channel_conversation_or_thread_are_refused_with_zero_rpcs() {
    // Without --channel, --conversation or --thread, `msg list` reads a DM history over
    // `msg.list`, which would drop these flags: refuse instead.
    let cases: [&[&str]; 4] = [
        &["msg", "list", "--after-id", M2],
        &["msg", "list", "--top-level-only"],
        &["msg", "list", "--headers-only"],
        &[
            "msg",
            "list",
            "--after-id",
            M2,
            "--limit",
            "5",
            "--headers-only",
        ],
    ];
    for case in cases {
        let (out, calls) = run_logged(case, json!({}));
        assert_eq!(out.exit_code, 1, "{case:?}: {}", out.stdout);
        assert!(calls.is_empty(), "{case:?} called the office: {calls:?}");
        let env: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(env["error"]["code"], "invalid_request", "{case:?}");
        let text = format!("{} {}", env["error"]["message"], env["error"]["hint"]);
        assert!(text.contains("--channel"), "{case:?}: {text}");
    }
    // With a thread alone they read that thread over `chat.messages`, flags kept.
    let (out, calls) = run_logged(
        &[
            "msg",
            "list",
            "--thread",
            M0,
            "--after-id",
            M2,
            "--headers-only",
        ],
        json!({ "conversation_id": M0, "messages": [] }),
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "chat.messages");
    assert_eq!(calls[0].1["after_id"], M2);
    assert_eq!(calls[0].1["headers_only"], true);
}

#[test]
fn msg_list_delta_cursor_pages_without_replacing_the_after_id_anchor() {
    let page = json!({
        "conversation_id": M0, "messages": [], "next_after_id": M2, "total": 4
    });
    let (out, calls) = run_logged(
        &[
            "msg",
            "list",
            "--channel",
            "#ops",
            "--after-id",
            M2,
            "--cursor",
            M0,
        ],
        page.clone(),
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let params = &calls[0].1;
    assert_eq!(
        (&params["after_id"], &params["page_after_id"]),
        (&json!(M2), &json!(M0)),
        "{params}"
    );
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        (&env["meta"]["total"], &env["meta"]["next_cursor"]),
        (&json!(4), &json!(M2))
    );

    // A since-read page sends the cursor as the page anchor and no after_id at all.
    let (_, calls) = run_logged(
        &[
            "msg",
            "list",
            "--channel",
            "#ops",
            "--since-read",
            "--cursor",
            M2,
        ],
        page,
    );
    let params = &calls[0].1;
    assert_eq!(params["since_read"], true);
    assert_eq!(params["page_after_id"], M2);
    assert!(params.get("after_id").is_none(), "{params}");

    // A non-message cursor on a delta read is refused before any call.
    let (out, calls) = run_logged(
        &[
            "msg",
            "list",
            "--channel",
            "#ops",
            "--after-id",
            M2,
            "--cursor",
            "7",
        ],
        json!({}),
    );
    assert_eq!(out.exit_code, 1, "{}", out.stdout);
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn msg_send_reply_ask_attach_flags_and_zero_overhead_when_omitted() {
    use crate::runtime::file_guard::{with_test_roots, FileRoots, RootEntry};
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;

    const STAGED_ID: &str = "0193a5c0-0000-7000-8000-000000000801";
    const EXISTING_ID: &str = "0193a5c0-0000-7000-8000-000000000802";

    struct AttachMock {
        calls: Vec<(String, Value)>,
    }
    impl OfficeTransport for AttachMock {
        fn call_method(
            &mut self,
            method: &str,
            params: Value,
        ) -> Result<Value, org_command::Refusal> {
            self.calls.push((method.to_owned(), params));
            match method {
                "attachment.upload_begin" => Ok(json!({
                    "upload": {
                        "upload_id": STAGED_ID,
                        "filename": "note.md",
                        "mime_type": "text/markdown",
                        "byte_count": 5,
                        "received_bytes": 0,
                        "committed": false,
                        "expires_at": "2026-11-27T01:00:00.000Z"
                    },
                    "chunk_size_bytes": 524288
                })),
                "attachment.upload_chunk" => {
                    Ok(json!({ "upload_id": STAGED_ID, "received_bytes": 5, "complete": true }))
                }
                "attachment.upload_commit" => Ok(json!({
                    "upload": {
                        "upload_id": STAGED_ID,
                        "filename": "note.md",
                        "mime_type": "text/markdown",
                        "byte_count": 5,
                        "received_bytes": 5,
                        "committed": true,
                        "expires_at": "2026-11-27T01:00:00.000Z",
                        "content_sha256": "0".repeat(64)
                    }
                })),
                "chat.send" => Ok(json!({
                    "id": M0,
                    "conversation_id": M2,
                    "thread_id": M0,
                    "local_seq": 1,
                    "origin_seq": 1,
                    "mentions": [],
                    "unmatched_mentions": []
                })),
                "msg.reply" => Ok(json!({
                    "id": M2,
                    "thread_id": M0,
                    "local_seq": 2,
                    "origin_seq": 2
                })),
                "chat.answer" => Ok(json!({
                    "ask_id": M0,
                    "conversation_id": M2,
                    "answer": { "by": M0, "at": "2026-11-27T00:00:00.000Z", "answers": [] }
                })),
                "chat.ask" => Ok(json!({
                    "status": "waiting",
                    "ask_id": M0,
                    "conversation_id": M2,
                    "thread_id": M0,
                    "local_seq": 3,
                    "origin_seq": 3
                })),
                other => panic!("unexpected RPC: {other}"),
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("note.md"), b"hello").unwrap();
    let roots = FileRoots {
        cwd: tmp.path().to_path_buf(),
        workspace_roots: vec![RootEntry::from_path(tmp.path().to_path_buf()).unwrap()],
        ..FileRoots::default()
    };

    with_test_roots(roots, || {
        // 1. Plain `msg send` without `--attach`: zero upload RPCs, no `attachment_ids` key.
        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "send".into(),
                "--to".into(),
                "owner".into(),
                "--body".into(),
                "plain".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        assert_eq!(t.0.calls.len(), 1);
        assert_eq!(t.0.calls[0].0, "chat.send");
        assert!(t.0.calls[0].1.get("attachment_ids").is_none());

        // 2. `msg send` with `--attach` + `--attachment-id` and omitted `--body`.
        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "send".into(),
                "--to".into(),
                "owner".into(),
                "--attach".into(),
                "note.md".into(),
                "--attachment-id".into(),
                EXISTING_ID.into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let send = t.0.calls.last().unwrap();
        assert_eq!(send.0, "chat.send");
        assert_eq!(send.1["body"], "");
        assert_eq!(send.1["attachment_ids"], json!([STAGED_ID, EXISTING_ID]));
        assert_eq!(t.0.calls[1].1["data_base64"], STANDARD.encode(b"hello"));

        // 3. `msg send` with neither `--body` nor attachments fails closed with zero RPCs.
        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &["msg".into(), "send".into(), "--to".into(), "owner".into()],
            &mut t,
        );
        assert_ne!(out.exit_code, 0, "{}", out.stdout);
        assert!(t.0.calls.is_empty());

        // 4. `msg reply` (thread) with `--attach` and omitted `--body`.
        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "reply".into(),
                "--id".into(),
                M0.into(),
                "--attach".into(),
                "note.md".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let reply = t.0.calls.last().unwrap();
        assert_eq!(reply.0, "msg.reply");
        assert_eq!(reply.1["attachment_ids"], json!([STAGED_ID]));
        assert!(reply.1.get("also_in_channel").is_none());

        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "reply".into(),
                "--id".into(),
                M0.into(),
                "--body".into(),
                "Visible update".into(),
                "--also-in-channel".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let reply = t.0.calls.last().unwrap();
        assert_eq!(reply.0, "msg.reply");
        assert_eq!(reply.1["also_in_channel"], true);

        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "reply".into(),
                "--id".into(),
                M0.into(),
                "--answer".into(),
                "[]".into(),
                "--also-in-channel".into(),
            ],
            &mut t,
        );
        assert_ne!(out.exit_code, 0, "{}", out.stdout);
        assert!(t.0.calls.is_empty());

        // 5. `msg reply --answer` with `--attach`.
        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "reply".into(),
                "--id".into(),
                M0.into(),
                "--answer".into(),
                r#"[{"question_id":"q1","option_ids":["yes"]}]"#.into(),
                "--attach".into(),
                "note.md".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let ans = t.0.calls.last().unwrap();
        assert_eq!(ans.0, "chat.answer");
        assert_eq!(ans.1["attachment_ids"], json!([STAGED_ID]));

        // 6. `msg ask` with `--attach` and `--attachment-id`.
        let mut t = TransportOffice(AttachMock { calls: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "ask".into(),
                "--to".into(),
                "owner".into(),
                "--prompt".into(),
                "Approve?".into(),
                "--attach".into(),
                "note.md".into(),
                "--attachment-id".into(),
                EXISTING_ID.into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let ask = t.0.calls.last().unwrap();
        assert_eq!(ask.0, "chat.ask");
        assert_eq!(ask.1["attachment_ids"], json!([STAGED_ID, EXISTING_ID]));
    });
}

#[test]
fn msg_attach_aborts_staged_uploads_on_downstream_error_and_accounts_for_answer_attachment_cap() {
    use org_command::Refusal;
    use org_proto::attachments::MESSAGE_ATTACHMENTS_MAX;
    use org_proto::ErrorCode;

    use crate::runtime::file_guard::{with_test_roots, FileRoots, RootEntry};
    use crate::runtime::transport::{OfficeTransport, TransportOffice};

    const STAGED_ID: &str = "0193a5c0-0000-7000-8000-000000000771";
    const EXISTING_ID: &str = "0193a5c0-0000-7000-8000-000000000772";

    struct FailingMsgMock {
        fail_method: &'static str,
        calls: Vec<(String, Value)>,
    }

    impl OfficeTransport for FailingMsgMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.calls.push((method.to_owned(), params));
            match method {
                "attachment.upload_begin" => Ok(json!({
                    "upload": {
                        "upload_id": STAGED_ID,
                        "filename": "note.md",
                        "mime_type": "text/markdown",
                        "byte_count": 5,
                        "received_bytes": 0,
                        "committed": false,
                        "expires_at": "2026-11-27T01:00:00.000Z"
                    },
                    "chunk_size_bytes": 65536
                })),
                "attachment.upload_chunk" => Ok(json!({
                    "upload_id": STAGED_ID,
                    "received_bytes": 5,
                    "complete": true
                })),
                "attachment.upload_commit" => Ok(json!({
                    "upload": {
                        "upload_id": STAGED_ID,
                        "filename": "note.md",
                        "mime_type": "text/markdown",
                        "byte_count": 5,
                        "received_bytes": 5,
                        "committed": true,
                        "expires_at": "2026-11-27T01:00:00.000Z",
                        "content_sha256": "0".repeat(64)
                    }
                })),
                "attachment.upload_abort" => Ok(json!({"aborted": true})),
                m if m == self.fail_method => Err(Refusal::new(
                    ErrorCode::Unavailable,
                    format!("{m} failed"),
                    "retry",
                )),
                "chat.answer" => Ok(json!({
                    "ask_id": M0,
                    "conversation_id": M2,
                    "answer": { "by": M0, "at": "2026-11-27T00:00:00.000Z", "answers": [] }
                })),
                other => panic!("unexpected RPC: {other}"),
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("note.md"), b"hello").unwrap();
    let roots = FileRoots {
        cwd: tmp.path().to_path_buf(),
        workspace_roots: vec![RootEntry::from_path(tmp.path().to_path_buf()).unwrap()],
        ..FileRoots::default()
    };

    with_test_roots(roots, || {
        // 1. Downstream failure on chat.send, msg.reply, chat.ask, and chat.answer aborts ONLY the
        //    freshly staged upload (never the pre-existing `--attachment-id`).
        let cases: &[(&'static str, Vec<&str>)] = &[
            (
                "chat.send",
                vec![
                    "msg",
                    "send",
                    "--to",
                    "owner",
                    "--attach",
                    "note.md",
                    "--attachment-id",
                    EXISTING_ID,
                ],
            ),
            (
                "msg.reply",
                vec![
                    "msg",
                    "reply",
                    "--id",
                    M0,
                    "--attach",
                    "note.md",
                    "--attachment-id",
                    EXISTING_ID,
                ],
            ),
            (
                "chat.ask",
                vec![
                    "msg",
                    "ask",
                    "--to",
                    "owner",
                    "--prompt",
                    "Approve?",
                    "--attach",
                    "note.md",
                    "--attachment-id",
                    EXISTING_ID,
                ],
            ),
            (
                "chat.answer",
                vec![
                    "msg",
                    "reply",
                    "--id",
                    M0,
                    "--answer",
                    r#"[{"question_id":"q1","option_ids":["yes"]}]"#,
                    "--attach",
                    "note.md",
                    "--attachment-id",
                    EXISTING_ID,
                ],
            ),
        ];
        for (fail_method, args) in cases {
            let mut t = TransportOffice(FailingMsgMock {
                fail_method,
                calls: vec![],
            });
            let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
            let out = crate::execute_with_office("agent-os", &owned, &mut t);
            assert_ne!(out.exit_code, 0, "{fail_method}: {}", out.stdout);
            let aborted: Vec<&str> =
                t.0.calls
                    .iter()
                    .filter(|(m, _)| m == "attachment.upload_abort")
                    .filter_map(|(_, p)| p["upload_id"].as_str())
                    .collect();
            assert_eq!(
                aborted,
                vec![STAGED_ID],
                "{fail_method} must abort only staged upload, calls: {:?}",
                t.0.calls
            );
        }

        // 2. `--answer` JSON with `MESSAGE_ATTACHMENTS_MAX` pre-existing IDs + 1 `--attach` fails
        //    with `too_large` BEFORE staging any upload (zero RPCs).
        let existing_ten: Vec<String> = (0..MESSAGE_ATTACHMENTS_MAX)
            .map(|i| format!("0193a5c0-0000-7000-8000-0000000008{i:02}"))
            .collect();
        let over_cap_answer = json!({
            "answers": [{"question_id": "q1", "option_ids": ["yes"]}],
            "attachment_ids": existing_ten,
        })
        .to_string();
        let mut t = TransportOffice(FailingMsgMock {
            fail_method: "none",
            calls: vec![],
        });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "reply".into(),
                "--id".into(),
                M0.into(),
                "--answer".into(),
                over_cap_answer,
                "--attach".into(),
                "note.md".into(),
            ],
            &mut t,
        );
        assert_ne!(out.exit_code, 0, "{}", out.stdout);
        let env: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(env["error"]["code"], "too_large");
        assert!(
            t.0.calls.is_empty(),
            "over-cap --answer must fail before staging any upload: {:?}",
            t.0.calls
        );

        // 3. `MESSAGE_ATTACHMENTS_MAX - 1` pre-existing IDs + 1 `--attach` succeeds at exact cap.
        let existing_nine: Vec<String> = (0..(MESSAGE_ATTACHMENTS_MAX - 1))
            .map(|i| format!("0193a5c0-0000-7000-8000-0000000009{i:02}"))
            .collect();
        let at_cap_answer = json!({
            "answers": [{"question_id": "q1", "option_ids": ["yes"]}],
            "attachment_ids": existing_nine,
        })
        .to_string();
        let mut t = TransportOffice(FailingMsgMock {
            fail_method: "none",
            calls: vec![],
        });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "msg".into(),
                "reply".into(),
                "--id".into(),
                M0.into(),
                "--answer".into(),
                at_cap_answer,
                "--attach".into(),
                "note.md".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let ans = t.0.calls.last().unwrap();
        assert_eq!(ans.0, "chat.answer");
        assert_eq!(
            ans.1["attachment_ids"].as_array().unwrap().len(),
            MESSAGE_ATTACHMENTS_MAX
        );
    });
}

#[test]
fn msg_watch_once_coalesces_burst_truncates_utf8_body_and_validates_flags() {
    use org_command::Refusal;
    use org_proto::ErrorCode;

    struct QueueWatchMock {
        calls: Vec<(String, Value, Duration)>,
        responses: std::collections::VecDeque<Result<Value, Refusal>>,
    }

    impl OfficeTransport for QueueWatchMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.call_method_with_timeout(method, params, Duration::from_secs(30))
        }

        fn call_method_with_timeout(
            &mut self,
            method: &str,
            params: Value,
            timeout: Duration,
        ) -> Result<Value, Refusal> {
            self.calls.push((method.to_owned(), params, timeout));
            self.responses
                .pop_front()
                .unwrap_or_else(|| Ok(json!({ "message": null })))
        }
    }

    fn wire_msg(id: &str, seq: u64, body: &str) -> Value {
        json!({
            "message": {
                "header": {
                    "id": id,
                    "thread_id": id,
                    "from_member_id": M0,
                    "from_display_name": "Owner",
                    "to_member_id": M2,
                    "to_display_name": "Ada",
                    "kind": "msg",
                    "priority": "normal",
                    "urgent": false,
                    "subject": "Ping",
                    "created_at": "2026-12-04T08:00:00.000Z",
                    "body_bytes": body.len() + 2,
                    "local_seq": seq,
                    "state": "unread"
                },
                "body": body
            }
        })
    }

    // 1. Over-limit `--coalesce-ms 5001` is refused before any RPC.
    let mut bad_t = TransportOffice(QueueWatchMock {
        calls: Vec::new(),
        responses: Default::default(),
    });
    let bad_out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "watch".into(),
            "--once".into(),
            "--coalesce-ms".into(),
            "5001".into(),
        ],
        &mut bad_t,
    );
    assert_eq!(bad_out.exit_code, 1, "{}", bad_out.stdout);
    assert!(bad_t.0.calls.is_empty());

    // 2. Burst of 2 messages (after an initial empty 90s hold) coalesces cleanly, advances
    //    `after_seq`, and truncates a >4 KiB multi-byte UTF-8 body on a valid char boundary.
    let big_emoji_body = "🚀".repeat(1_100); // 4,400 UTF-8 bytes
    let mut mock = TransportOffice(QueueWatchMock {
        calls: Vec::new(),
        responses: std::collections::VecDeque::from([
            Ok(json!({ "message": null })),
            Ok(wire_msg(M0, 10, &big_emoji_body)),
            Ok(wire_msg(M2, 11, "second")),
            Ok(json!({ "message": null })),
        ]),
    });
    let out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "watch".into(),
            "--once".into(),
            "--coalesce-ms".into(),
            "500".into(),
            "--from".into(),
            "@owner".into(),
            "--urgent-only".into(),
            "--after-seq".into(),
            "5".into(),
        ],
        &mut mock,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    let items = env["data"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{env}");
    assert_eq!(items[0]["id"], M0);
    assert_eq!(items[0]["local_seq"], 10);
    assert_eq!(items[0]["truncated"], true);
    assert_eq!(items[0]["body_bytes"], 4_400);
    assert_eq!(items[0]["body"].as_str().unwrap().len(), 4_096);
    assert_eq!(items[1]["id"], M2);
    assert_eq!(items[1]["local_seq"], 11);
    assert_eq!(items[1]["truncated"], false);
    assert_eq!(items[1]["body"], "second");
    assert_eq!(items[1]["body_bytes"], 6);

    // Verify zero-poll cursored `after_seq` progression across calls.
    assert_eq!(mock.0.calls[0].0, "msg.wait");
    assert_eq!(mock.0.calls[0].1["after_seq"], 5);
    assert_eq!(mock.0.calls[0].1["from"], "@owner");
    assert_eq!(mock.0.calls[0].1["urgent_only"], true);
    assert_eq!(mock.0.calls[1].1["after_seq"], 5);
    assert_eq!(mock.0.calls[2].1["after_seq"], 10);
    assert_eq!(mock.0.calls[3].1["after_seq"], 11);

    // 3. Continuous stream emits one escaped NDJSON line per message and exits cleanly on
    //    `BrokenPipe` (exit 0) and on lease revoke/office stop (exit 1 + failure envelope).
    let hostile_body = "hi\u{2028}\u{202e}line";
    let mut stream_mock = QueueWatchMock {
        calls: Vec::new(),
        responses: std::collections::VecDeque::from([
            Ok(wire_msg(M0, 20, hostile_body)),
            Ok(json!({ "message": null })),
            Err(Refusal::new(
                ErrorCode::NotAuthorized,
                "External session revoked.",
                "Run `agent-os login` again.",
            )),
        ]),
    };
    let plan = crate::prepare_msg_watch_stream(
        "agent-os",
        &[
            "msg".into(),
            "watch".into(),
            "--after-seq".into(),
            "19".into(),
        ],
        None,
    );
    let crate::MsgWatchPlan::Stream(opts) = plan else {
        panic!("expected continuous stream plan");
    };
    let mut buf = Vec::new();
    let code = crate::run_msg_watch_stream(&opts, &mut buf, &mut stream_mock);
    assert_eq!(code, 1);
    let text = String::from_utf8(buf).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        !lines[0].contains('\u{2028}') && !lines[0].contains('\u{202e}'),
        "NDJSON line must escape line-separator and bidi controls: {}",
        lines[0]
    );
    let first: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first["id"], M0);
    assert_eq!(first["local_seq"], 20);
    assert_eq!(first["body"], hostile_body);
    let err_env: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(err_env["ok"], false);
    assert_eq!(err_env["error"]["code"], "not_authorized");

    // BrokenPipe exits 0 cleanly without error noise.
    struct BrokenPipeWriter;
    impl std::io::Write for BrokenPipeWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut pipe_mock = QueueWatchMock {
        calls: Vec::new(),
        responses: std::collections::VecDeque::from([Ok(wire_msg(M0, 30, "hello"))]),
    };
    let pipe_code = crate::run_msg_watch_stream(&opts, &mut BrokenPipeWriter, &mut pipe_mock);
    assert_eq!(pipe_code, 0);

    // `prepare_msg_watch_stream` returns NotStream for `--once` and Finished for `--help`/`--dry-run`.
    assert!(matches!(
        crate::prepare_msg_watch_stream(
            "agent-os",
            &["msg".into(), "watch".into(), "--once".into()],
            None,
        ),
        crate::MsgWatchPlan::NotStream
    ));
    let crate::MsgWatchPlan::Finished(help_out) = crate::prepare_msg_watch_stream(
        "agent-os",
        &["msg".into(), "watch".into(), "--help".into()],
        None,
    ) else {
        panic!("expected Finished for --help");
    };
    assert_eq!(help_out.exit_code, 0);
    assert!(help_out.stdout.contains("--coalesce-ms"));
    let crate::MsgWatchPlan::Finished(dry_out) = crate::prepare_msg_watch_stream(
        "agent-os",
        &["msg".into(), "watch".into(), "--dry-run".into()],
        None,
    ) else {
        panic!("expected Finished for --dry-run");
    };
    assert_eq!(dry_out.exit_code, 2);
}

#[test]
fn msg_read_and_list_surface_attachments_metadata() {
    const ATT_ID: &str = "0193a5c0-0000-7000-8000-000000000555";
    struct AttachmentMsgMock;
    impl OfficeTransport for AttachmentMsgMock {
        fn call_method(
            &mut self,
            method: &str,
            _params: Value,
        ) -> Result<Value, org_command::Refusal> {
            match method {
                "msg.read" => Ok(json!({
                    "message": {
                        "header": {
                            "id": M0,
                            "thread_id": M0,
                            "from_member_id": "0193a5c0-0000-7000-8000-000000000001",
                            "from_display_name": "Owner",
                            "to_member_id": "0193a5c0-0000-7000-8000-000000000002",
                            "to_display_name": "Vega",
                            "kind": "msg",
                            "priority": "normal",
                            "urgent": false,
                            "created_at": "2026-12-03T07:00:00.000Z",
                            "body_bytes": 12,
                            "meta_bytes": 0,
                            "local_seq": 1,
                            "state": "read"
                        },
                        "body": "see attached",
                        "attachments": [{
                            "id": ATT_ID,
                            "title": "Mockup",
                            "filename": "mockup.png",
                            "artifact_status": "final",
                            "mime_type": "image/png",
                            "byte_count": 4096,
                            "width": 640,
                            "height": 480,
                            "uploaded_by_employee_id": "0193a5c0-0000-7000-8000-000000000001",
                            "created_at": "2026-12-03T07:00:00.000Z"
                        }]
                    }
                })),
                "chat.messages" => Ok(json!({
                    "conversation_id": "0193a5c0-0000-7000-8000-000000000777",
                    "messages": [{
                        "id": M0,
                        "conversation_id": "0193a5c0-0000-7000-8000-000000000777",
                        "thread_id": M0,
                        "sender_kind": "person",
                        "sender_employee_id": "0193a5c0-0000-7000-8000-000000000001",
                        "sender_display_name": "Owner",
                        "kind": "msg",
                        "priority": "normal",
                        "body": "see attached",
                        "created_at": "2026-12-03T07:00:00.000Z",
                        "origin_sequence": 1,
                        "attachment_count": 1,
                        "attachments": [{
                            "id": ATT_ID,
                            "title": "Mockup",
                            "filename": "mockup.png",
                            "artifact_status": "final",
                            "mime_type": "image/png",
                            "byte_count": 4096,
                            "width": 640,
                            "height": 480,
                            "uploaded_by_employee_id": "0193a5c0-0000-7000-8000-000000000001",
                            "created_at": "2026-12-03T07:00:00.000Z"
                        }]
                    }]
                })),
                other => panic!("unexpected RPC {other}"),
            }
        }
    }

    let mut office = TransportOffice(AttachmentMsgMock);
    let read_out = crate::execute_with_office(
        "agent-os",
        &["msg".into(), "read".into(), "--id".into(), M0.into()],
        &mut office,
    );
    assert_eq!(read_out.exit_code, 0, "{}", read_out.stdout);
    let read_env: Value = serde_json::from_str(&read_out.stdout).unwrap();
    assert_eq!(read_env["data"]["attachments"][0]["id"], ATT_ID);
    assert_eq!(read_env["data"]["attachments"][0]["filename"], "mockup.png");
    assert_eq!(read_env["data"]["attachments"][0]["mime_type"], "image/png");
    assert_eq!(read_env["data"]["attachments"][0]["byte_count"], 4096);

    let list_out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "list".into(),
            "--conversation".into(),
            "0193a5c0-0000-7000-8000-000000000777".into(),
        ],
        &mut office,
    );
    assert_eq!(list_out.exit_code, 0, "{}", list_out.stdout);
    let list_env: Value = serde_json::from_str(&list_out.stdout).unwrap();
    assert_eq!(list_env["data"][0]["attachment_count"], 1);
    assert_eq!(list_env["data"][0]["attachments"][0]["id"], ATT_ID);
    assert_eq!(
        list_env["data"][0]["attachments"][0]["filename"],
        "mockup.png"
    );
}

#[test]
fn msg_inbox_and_read_surface_sender_kind_and_audience_and_omit_unknown_variants() {
    const M1: &str = "0190a5d2-7c3e-7a01-8b2c-3d4e5f6071a1";
    struct AudienceMock;
    impl OfficeTransport for AudienceMock {
        fn call_method(
            &mut self,
            method: &str,
            params: Value,
        ) -> Result<Value, org_command::Refusal> {
            match method {
                "chat.inbox" => Ok(json!({
                    "items": [
                        {
                            "id": M0,
                            "conversation_id": "0193a5c0-0000-7000-8000-000000000777",
                            "thread_id": M0,
                            "from_member_id": "0193a5c0-0000-7000-8000-000000000001",
                            "from_display_name": "Owner",
                            "sender_kind": "person",
                            "audience": "human",
                            "kind": "msg",
                            "priority": "normal",
                            "urgent": false,
                            "created_at": "2026-12-04T07:00:00.000Z",
                            "state": "unread",
                            "triage_gen": 0,
                            "delivered_because": "addressed",
                            "local_seq": 1
                        },
                        {
                            "id": M1,
                            "conversation_id": "0193a5c0-0000-7000-8000-000000000778",
                            "thread_id": M1,
                            "from_member_id": "0193a5c0-0000-7000-8000-000000000003",
                            "from_display_name": "Ada",
                            "sender_kind": "agent",
                            "audience": "agent_only",
                            "kind": "msg",
                            "priority": "normal",
                            "urgent": false,
                            "created_at": "2026-12-04T07:01:00.000Z",
                            "state": "unread",
                            "triage_gen": 0,
                            "delivered_because": "addressed",
                            "local_seq": 2
                        },
                        {
                            "id": "0193a5c0-0000-7000-8000-000000000199",
                            "conversation_id": "0193a5c0-0000-7000-8000-000000000779",
                            "thread_id": "0193a5c0-0000-7000-8000-000000000199",
                            "from_member_id": "office",
                            "from_display_name": "office",
                            "sender_kind": "future_kind",
                            "audience": "future_audience",
                            "kind": "msg",
                            "priority": "normal",
                            "urgent": false,
                            "created_at": "2026-12-04T07:02:00.000Z",
                            "state": "unread",
                            "triage_gen": 0,
                            "delivered_because": "addressed",
                            "local_seq": 3
                        }
                    ]
                })),
                "msg.read" => {
                    let id = params["id"].as_str().unwrap_or(M0);
                    let (sk, aud) = if id == M1 {
                        (Some("agent"), Some("agent_only"))
                    } else if id == "0193a5c0-0000-7000-8000-000000000199" {
                        (Some("future_kind"), Some("future_audience"))
                    } else {
                        (Some("person"), Some("human"))
                    };
                    Ok(json!({
                        "message": {
                            "header": {
                                "id": id,
                                "thread_id": id,
                                "from_member_id": "0193a5c0-0000-7000-8000-000000000001",
                                "from_display_name": "Sender",
                                "sender_kind": sk,
                                "audience": aud,
                                "to_member_id": "0193a5c0-0000-7000-8000-000000000002",
                                "to_display_name": "Vega",
                                "kind": "msg",
                                "priority": "normal",
                                "urgent": false,
                                "created_at": "2026-12-04T07:00:00.000Z",
                                "body_bytes": 5,
                                "meta_bytes": 0,
                                "local_seq": 1,
                                "state": "read"
                            },
                            "body": "hello"
                        }
                    }))
                }
                other => panic!("unexpected RPC {other}"),
            }
        }
    }

    let mut office = TransportOffice(AudienceMock);
    let inbox_out =
        crate::execute_with_office("agent-os", &["msg".into(), "inbox".into()], &mut office);
    assert_eq!(inbox_out.exit_code, 0, "{}", inbox_out.stdout);
    let inbox_env: Value = serde_json::from_str(&inbox_out.stdout).unwrap();
    assert_eq!(inbox_env["data"][0]["sender_kind"], "person");
    assert_eq!(inbox_env["data"][0]["audience"], "human");
    assert_eq!(inbox_env["data"][1]["sender_kind"], "agent");
    assert_eq!(inbox_env["data"][1]["audience"], "agent_only");
    assert!(inbox_env["data"][2].get("sender_kind").is_none());
    assert!(inbox_env["data"][2].get("audience").is_none());

    for (id, want_sk, want_aud) in [
        (M0, Some("person"), Some("human")),
        (M1, Some("agent"), Some("agent_only")),
        ("0193a5c0-0000-7000-8000-000000000199", None, None),
    ] {
        let out = crate::execute_with_office(
            "agent-os",
            &["msg".into(), "read".into(), "--id".into(), id.into()],
            &mut office,
        );
        assert_eq!(out.exit_code, 0, "{id}: {}", out.stdout);
        let env: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(
            env["data"].get("sender_kind").and_then(Value::as_str),
            want_sk
        );
        assert_eq!(
            env["data"].get("audience").and_then(Value::as_str),
            want_aud
        );
    }
}

#[test]
fn msg_send_surfaces_mentions_outside_conversation_only_when_non_empty() {
    struct OutsideMentionMock {
        outside: Vec<&'static str>,
    }
    impl OfficeTransport for OutsideMentionMock {
        fn call_method(
            &mut self,
            method: &str,
            _params: Value,
        ) -> Result<Value, org_command::Refusal> {
            assert_eq!(method, "chat.send");
            Ok(json!({
                "id": M0,
                "conversation_id": M2,
                "thread_id": M0,
                "local_seq": 1,
                "origin_seq": 1,
                "mentions": [],
                "mentions_outside_conversation": self.outside,
                "unmatched_mentions": []
            }))
        }
    }

    let mut with_outside = TransportOffice(OutsideMentionMock {
        outside: vec!["ui-eng", "ui-eng2"],
    });
    let out = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "send".into(),
            "--to".into(),
            "owner".into(),
            "--body".into(),
            "Synced with @ui-eng and @ui-eng2".into(),
        ],
        &mut with_outside,
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        env["data"]["mentions_outside_conversation"],
        json!(["ui-eng", "ui-eng2"])
    );
    assert_eq!(env["data"]["unmatched_mentions"], json!([]));

    let mut empty_outside = TransportOffice(OutsideMentionMock { outside: vec![] });
    let out_empty = crate::execute_with_office(
        "agent-os",
        &[
            "msg".into(),
            "send".into(),
            "--to".into(),
            "owner".into(),
            "--body".into(),
            "Plain DM".into(),
        ],
        &mut empty_outside,
    );
    assert_eq!(out_empty.exit_code, 0, "{}", out_empty.stdout);
    let env_empty: Value = serde_json::from_str(&out_empty.stdout).unwrap();
    assert!(env_empty["data"]
        .as_object()
        .unwrap()
        .get("mentions_outside_conversation")
        .is_none());
}
