use org_command::Refusal;
use serde_json::{json, Value};

use crate::runtime::transport::{OfficeTransport, TransportOffice};

struct EchoTransport {
    seen: Vec<(String, Value)>,
}

impl OfficeTransport for EchoTransport {
    fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        self.seen.push((method.to_owned(), params));
        match method {
            "tasks.create"
            | "tasks.update"
            | "tasks.transition"
            | "tasks.assign"
            | "tasks.watch"
            | "tasks.unwatch"
            | "tasks.add_dependency"
            | "tasks.remove_dependency" => Ok(json!({
                "task": {
                    "id": "0193a5c0-0000-7000-8000-000000000100",
                    "office_code": "A",
                    "number": 1,
                    "key": "T-A1",
                    "revision": 2,
                    "team_id": "0193a5c0-0000-7000-8000-000000000010",
                    "type": "task",
                    "title": "Test",
                    "status": "in_progress",
                    "body_markdown": "",
                    "priority": "high",
                    "rank_order": 1,
                    "labels": ["backend", "security"],
                    "reference_files": ["docs/a.md"],
                    "modified_files": ["src/a.rs"],
                    "depends_on": [],
                    "dependents": [],
                    "created_by_kind": "employee",
                    "updated_by_kind": "employee",
                    "checklist_total": 0,
                    "checklist_done": 0,
                    "comment_count": 0,
                    "watcher_count": 0
                }
            })),
            "tasks.list" => Ok(json!({ "tasks": [], "total": 0 })),
            "tasks.labels" => Ok(json!({ "labels": [{ "label": "security", "task_count": 2 }] })),
            "tasks.notes.add" | "tasks.notes.get" | "tasks.notes.update" => Ok(json!({
                "note": {
                    "id": "0193a5c0-0000-7000-8000-000000000400",
                    "task_id": "0193a5c0-0000-7000-8000-000000000100",
                    "author_id": "0193a5c0-0000-7000-8000-000000000001",
                    "revision": 1,
                    "body_markdown": "Private note",
                    "created_at": "2026-11-22T00:00:00.000Z",
                    "updated_at": "2026-11-22T00:00:00.000Z",
                    "editable": true
                }
            })),
            "tasks.notes.list" => Ok(json!({
                "task_id": "0193a5c0-0000-7000-8000-000000000100",
                "notes": []
            })),
            "tasks.notes.remove" => Ok(json!({
                "note_id": "0193a5c0-0000-7000-8000-000000000400",
                "task_id": "0193a5c0-0000-7000-8000-000000000100",
                "revision": 2,
                "deleted_at": "2026-11-22T00:01:00.000Z"
            })),
            "tasks.checklist.add" | "tasks.checklist.check" => Ok(json!({
                "task": {
                    "id": "0193a5c0-0000-7000-8000-000000000100",
                    "office_code": "A",
                    "number": 1,
                    "key": "T-A1",
                    "revision": 3,
                    "team_id": "0193a5c0-0000-7000-8000-000000000010",
                    "type": "task",
                    "title": "Test",
                    "status": "todo",
                    "body_markdown": "",
                    "priority": "normal",
                    "labels": [],
                    "reference_files": [],
                    "modified_files": [],
                    "depends_on": [],
                    "dependents": [],
                    "created_by_kind": "employee",
                    "updated_by_kind": "employee",
                    "checklist_total": 1,
                    "checklist_done": 0,
                    "comment_count": 0,
                    "watcher_count": 0
                },
                "checklist": [{
                    "id": "0193a5c0-0000-7000-8000-000000000200",
                    "position": 0,
                    "text": "Step 1",
                    "required": true,
                    "done": false,
                    "revision": 1
                }]
            })),
            _ => Ok(json!({})),
        }
    }
}

#[test]
fn cli_15_task_and_checklist_commands_dispatch_with_task_77_fields() {
    let mut office = TransportOffice(EchoTransport { seen: Vec::new() });
    let args: Vec<String> = [
        "task",
        "create",
        "--title",
        "Auth",
        "--team-id",
        "0193a5c0-0000-7000-8000-000000000010",
        "--order",
        "1",
        "--labels",
        "backend",
        "--labels",
        "security",
        "--reference-files",
        "docs/a.md",
        "--modified-files",
        "src/a.rs",
        "--depends-on",
        "T-A0",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let out = crate::execute_with_office("agent-os", &args, &mut office);
    assert_eq!(out.exit_code, 0, "stdout: {}", out.stdout);
    assert_eq!(office.0.seen[0].0, "tasks.create");
    assert_eq!(office.0.seen[0].1["rank_order"], 1);
    assert_eq!(office.0.seen[0].1["labels"], json!(["backend", "security"]));
    assert_eq!(office.0.seen[0].1["reference_files"], json!(["docs/a.md"]));
    assert_eq!(office.0.seen[0].1["modified_files"], json!(["src/a.rs"]));
    assert_eq!(office.0.seen[0].1["depends_on"], json!(["T-A0"]));

    let list_args: Vec<String> = [
        "task",
        "list",
        "--labels",
        "backend",
        "--labels",
        "security",
        "--label-match",
        "all",
        "--sort",
        "order",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let out2 = crate::execute_with_office("agent-os", &list_args, &mut office);
    assert_eq!(out2.exit_code, 0, "stdout: {}", out2.stdout);
    assert_eq!(office.0.seen[1].0, "tasks.list");

    let chk_args: Vec<String> = [
        "checklist",
        "add",
        "--task",
        "T-A1",
        "--text",
        "Step 1",
        "--required",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let out3 = crate::execute_with_office("agent-os", &chk_args, &mut office);
    assert_eq!(out3.exit_code, 0, "stdout: {}", out3.stdout);
    assert_eq!(office.0.seen[2].0, "tasks.checklist.add");

    // A retry with the same key repeats command_id and task_id.
    let retry_args: Vec<String> = [
        "task",
        "create",
        "--idempotency-key",
        "0193a5c0-0000-7000-8000-0000000000a6",
        "--title",
        "Retryable",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let r1 = crate::execute_with_office("agent-os", &retry_args, &mut office);
    let r2 = crate::execute_with_office("agent-os", &retry_args, &mut office);
    assert_eq!(r1.exit_code, 0);
    assert_eq!(r2.exit_code, 0);
    assert_eq!(
        office.0.seen[3].1["command_id"],
        office.0.seen[4].1["command_id"]
    );
    assert_eq!(office.0.seen[3].1["task_id"], office.0.seen[4].1["task_id"]);
    assert!(org_proto::is_uuid_v7(
        office.0.seen[3].1["command_id"].as_str().unwrap()
    ));

    // --dry-run must refuse before contacting transport.
    let before = office.0.seen.len();
    let dry_args: Vec<String> = ["task", "create", "--dry-run", "--title", "Should not run"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let dry_out = crate::execute_with_office("agent-os", &dry_args, &mut office);
    assert_ne!(dry_out.exit_code, 0);
    assert_eq!(office.0.seen.len(), before);

    // checklist check --undone sends done=false.
    let uncheck_args: Vec<String> = [
        "checklist",
        "check",
        "--task",
        "T-A1",
        "--step-id",
        "0193a5c0-0000-7000-8000-000000000999",
        "--undone",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let uncheck_out = crate::execute_with_office("agent-os", &uncheck_args, &mut office);
    assert_eq!(uncheck_out.exit_code, 0, "stdout: {}", uncheck_out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["done"], json!(false));

    // `task note add|list|update|remove` alias rewrites to `task-note` (TASK-50 AC #3).
    let note_add: Vec<String> = [
        "task",
        "note",
        "add",
        "--idempotency-key",
        "0193a5c0-0000-7000-8000-0000000000a7",
        "--task",
        "T-A1",
        "--text",
        "My private plan",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let n1 = crate::execute_with_office("agent-os", &note_add, &mut office);
    let n2 = crate::execute_with_office("agent-os", &note_add, &mut office);
    assert_eq!(n1.exit_code, 0, "stdout: {}", n1.stdout);
    assert_eq!(n2.exit_code, 0, "stdout: {}", n2.stdout);
    let len = office.0.seen.len();
    assert_eq!(office.0.seen[len - 2].0, "tasks.notes.add");
    assert_eq!(
        office.0.seen[len - 2].1["note_id"],
        office.0.seen[len - 1].1["note_id"]
    );

    let note_list: Vec<String> = ["task", "note", "list", "--task", "T-A1"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        crate::execute_with_office("agent-os", &note_list, &mut office).exit_code,
        0
    );
}

#[test]
fn task_create_update_comment_inspect_attachments_and_zero_overhead() {
    use crate::runtime::file_guard::{with_test_roots, FileRoots, RootEntry};

    const STAGED_ID: &str = "0193a5c0-0000-7000-8000-000000000901";
    const EXISTING_ID: &str = "0193a5c0-0000-7000-8000-000000000902";
    const REMOVE_ID: &str = "0193a5c0-0000-7000-8000-000000000903";

    struct TaskAttachMock {
        seen: Vec<(String, Value)>,
    }

    fn task_json() -> Value {
        json!({
            "id": "0193a5c0-0000-7000-8000-000000000100",
            "office_code": "A",
            "number": 1,
            "key": "T-A1",
            "revision": 2,
            "team_id": "0193a5c0-0000-7000-8000-000000000010",
            "type": "task",
            "title": "Test",
            "status": "todo",
            "body_markdown": "",
            "priority": "normal",
            "labels": [],
            "reference_files": [],
            "modified_files": [],
            "depends_on": [],
            "dependents": [],
            "created_by_kind": "employee",
            "updated_by_kind": "employee",
            "checklist_total": 0,
            "checklist_done": 0,
            "comment_count": 1,
            "watcher_count": 0
        })
    }

    fn meta_json(id: &str) -> Value {
        json!({
            "id": id,
            "filename": "spec.md",
            "title": "Spec",
            "artifact_status": "final",
            "mime_type": "text/markdown",
            "byte_count": 5,
            "uploaded_by_employee_id": "0193a5c0-0000-7000-8000-000000000020",
            "created_at": "2026-11-27T00:00:00.000Z"
        })
    }

    impl OfficeTransport for TaskAttachMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.seen.push((method.to_owned(), params));
            match method {
                "attachment.upload_begin" => Ok(json!({
                    "upload": {
                        "upload_id": STAGED_ID,
                        "filename": "spec.md",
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
                        "filename": "spec.md",
                        "mime_type": "text/markdown",
                        "byte_count": 5,
                        "received_bytes": 5,
                        "committed": true,
                        "expires_at": "2026-11-27T01:00:00.000Z",
                        "content_sha256": "0".repeat(64)
                    }
                })),
                "tasks.create" | "tasks.update" => Ok(json!({ "task": task_json() })),
                "tasks.comment" => Ok(json!({
                    "task": task_json(),
                    "comment": {
                        "id": "0193a5c0-0000-7000-8000-000000000300",
                        "position": 0,
                        "author_id": "0193a5c0-0000-7000-8000-000000000020",
                        "created_at": "2026-11-27T00:00:00.000Z",
                        "body_markdown": "",
                        "attachments": [meta_json(STAGED_ID)]
                    }
                })),
                "tasks.inspect" => Ok(json!({
                    "task": task_json(),
                    "checklist": [],
                    "comments": [{
                        "id": "0193a5c0-0000-7000-8000-000000000300",
                        "position": 0,
                        "author_id": "0193a5c0-0000-7000-8000-000000000020",
                        "created_at": "2026-11-27T00:00:00.000Z",
                        "body_markdown": "",
                        "attachments": [meta_json(STAGED_ID)]
                    }],
                    "attachments": [meta_json(EXISTING_ID)],
                    "depends_on_tasks": [],
                    "dependent_tasks": [],
                    "watchers": [],
                    "history": []
                })),
                other => panic!("unexpected RPC: {other}"),
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("spec.md"), b"hello").unwrap();
    let roots = FileRoots {
        cwd: tmp.path().to_path_buf(),
        workspace_roots: vec![RootEntry::from_path(tmp.path().to_path_buf()).unwrap()],
        ..FileRoots::default()
    };

    with_test_roots(roots, || {
        // 1. Plain `task create` without `--attach`: only 1 RPC (`tasks.create`).
        let mut t = TransportOffice(TaskAttachMock { seen: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "task".into(),
                "create".into(),
                "--title".into(),
                "Plain".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        assert_eq!(t.0.seen.len(), 1);
        assert_eq!(t.0.seen[0].0, "tasks.create");

        // 2. `task create --attach --attachment-id`.
        let mut t = TransportOffice(TaskAttachMock { seen: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "task".into(),
                "create".into(),
                "--title".into(),
                "With files".into(),
                "--attach".into(),
                "spec.md".into(),
                "--attachment-id".into(),
                EXISTING_ID.into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let create = t.0.seen.last().unwrap();
        assert_eq!(create.0, "tasks.create");
        assert_eq!(create.1["attachment_ids"], json!([STAGED_ID, EXISTING_ID]));

        // 3. `task update --if-match 1 --attach --add-attachment --remove-attachment`.
        let mut t = TransportOffice(TaskAttachMock { seen: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "task".into(),
                "update".into(),
                "--task".into(),
                "T-A1".into(),
                "--if-match".into(),
                "1".into(),
                "--attach".into(),
                "spec.md".into(),
                "--add-attachment".into(),
                EXISTING_ID.into(),
                "--remove-attachment".into(),
                REMOVE_ID.into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let update = t.0.seen.last().unwrap();
        assert_eq!(update.0, "tasks.update");
        assert_eq!(update.1["add_attachments"], json!([STAGED_ID, EXISTING_ID]));
        assert_eq!(update.1["remove_attachments"], json!([REMOVE_ID]));

        // 4. `task comment --attach` (body omitted!) and empty comment refusal.
        let mut t = TransportOffice(TaskAttachMock { seen: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "task".into(),
                "comment".into(),
                "--task".into(),
                "T-A1".into(),
                "--attach".into(),
                "spec.md".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let comment = t.0.seen.last().unwrap();
        assert_eq!(comment.0, "tasks.comment");
        assert_eq!(comment.1["attachment_ids"], json!([STAGED_ID]));

        let mut t = TransportOffice(TaskAttachMock { seen: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "task".into(),
                "comment".into(),
                "--task".into(),
                "T-A1".into(),
            ],
            &mut t,
        );
        assert_ne!(out.exit_code, 0, "{}", out.stdout);
        assert!(t.0.seen.is_empty());

        // 5. `task inspect` surfaces task and comment attachments.
        let mut t = TransportOffice(TaskAttachMock { seen: vec![] });
        let out = crate::execute_with_office(
            "agent-os",
            &[
                "task".into(),
                "inspect".into(),
                "--task".into(),
                "T-A1".into(),
            ],
            &mut t,
        );
        assert_eq!(out.exit_code, 0, "{}", out.stdout);
        let env: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(env["data"]["attachments"][0]["id"], EXISTING_ID);
        assert_eq!(
            env["data"]["comments"][0]["attachments"][0]["id"],
            STAGED_ID
        );
    });
}

#[test]
fn task_attach_aborts_staged_uploads_on_downstream_rpc_error() {
    use org_command::Refusal;
    use org_proto::ErrorCode;

    use crate::runtime::file_guard::{with_test_roots, FileRoots, RootEntry};
    use crate::runtime::transport::{OfficeTransport, TransportOffice};

    const STAGED_ID: &str = "0193a5c0-0000-7000-8000-000000000881";
    const EXISTING_ID: &str = "0193a5c0-0000-7000-8000-000000000882";

    struct FailingTaskMock {
        fail_method: &'static str,
        seen: Vec<(String, Value)>,
    }

    impl OfficeTransport for FailingTaskMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.seen.push((method.to_owned(), params));
            match method {
                "attachment.upload_begin" => Ok(json!({
                    "upload": {
                        "upload_id": STAGED_ID,
                        "filename": "spec.md",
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
                        "filename": "spec.md",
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
                    ErrorCode::Conflict,
                    format!("{m} failed"),
                    "retry",
                )),
                other => panic!("unexpected RPC: {other}"),
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("spec.md"), b"hello").unwrap();
    let roots = FileRoots {
        cwd: tmp.path().to_path_buf(),
        workspace_roots: vec![RootEntry::from_path(tmp.path().to_path_buf()).unwrap()],
        ..FileRoots::default()
    };

    with_test_roots(roots, || {
        let cases: &[(&'static str, Vec<&str>)] = &[
            (
                "tasks.create",
                vec![
                    "task",
                    "create",
                    "--title",
                    "Fail",
                    "--attach",
                    "spec.md",
                    "--attachment-id",
                    EXISTING_ID,
                ],
            ),
            (
                "tasks.update",
                vec![
                    "task",
                    "update",
                    "--task",
                    "T-A1",
                    "--if-match",
                    "1",
                    "--attach",
                    "spec.md",
                    "--add-attachment",
                    EXISTING_ID,
                ],
            ),
            (
                "tasks.comment",
                vec![
                    "task",
                    "comment",
                    "--task",
                    "T-A1",
                    "--attach",
                    "spec.md",
                    "--attachment-id",
                    EXISTING_ID,
                ],
            ),
        ];
        for (fail_method, args) in cases {
            let mut t = TransportOffice(FailingTaskMock {
                fail_method,
                seen: vec![],
            });
            let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
            let out = crate::execute_with_office("agent-os", &owned, &mut t);
            assert_ne!(out.exit_code, 0, "{fail_method}: {}", out.stdout);
            let aborted: Vec<&str> =
                t.0.seen
                    .iter()
                    .filter(|(m, _)| m == "attachment.upload_abort")
                    .filter_map(|(_, p)| p["upload_id"].as_str())
                    .collect();
            assert_eq!(
                aborted,
                vec![STAGED_ID],
                "{fail_method} must abort only freshly staged upload, calls: {:?}",
                t.0.seen
            );
        }
    });
}

#[test]
fn task_90_surgical_checklist_fields_pruning_and_task_update_cli() {
    use org_proto::{ApiError, ConflictDetail, ConflictEvent, ConflictSummary};

    use crate::runtime::binding::map_client_error;

    struct AxMock {
        seen: Vec<(String, Value)>,
        fail_update_conflict: bool,
    }

    fn sample_task(rev: u64) -> Value {
        json!({
            "id": "0193a5c0-0000-7000-8000-000000000100",
            "office_code": "A",
            "number": 1,
            "key": "T-A1",
            "revision": rev,
            "team_id": "0193a5c0-0000-7000-8000-000000000010",
            "type": "task",
            "work_type": "run",
            "title": "AX Task",
            "status": "in_progress",
            "priority": "high",
            "effort": 5,
            "severity": "major",
            "labels": [],
            "reference_files": [],
            "modified_files": [],
            "depends_on": [],
            "dependents": [],
            "created_by_kind": "employee",
            "updated_by_kind": "employee",
            "checklist_total": 3,
            "checklist_done": 1,
            "comment_count": 0,
            "watcher_count": 0
        })
    }

    fn sample_steps() -> Value {
        json!([
            {
                "id": "0193a5c0-0000-7000-8000-000000000201",
                "section": "acceptance",
                "position": 0,
                "text": "AC 1",
                "required": true,
                "done": true,
                "revision": 2
            },
            {
                "id": "0193a5c0-0000-7000-8000-000000000202",
                "section": "acceptance",
                "position": 1,
                "text": "AC 2",
                "required": true,
                "done": false,
                "revision": 1
            },
            {
                "id": "0193a5c0-0000-7000-8000-000000000203",
                "section": "work",
                "position": 0,
                "text": "Work 1",
                "required": false,
                "done": false,
                "revision": 1
            }
        ])
    }

    impl OfficeTransport for AxMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.seen.push((method.to_owned(), params.clone()));
            match method {
                "tasks.inspect" => {
                    // Simulate pruned server response (omitting body_markdown, comments, etc.).
                    Ok(json!({
                        "task": sample_task(4),
                        "checklist": sample_steps()
                    }))
                }
                "tasks.history" => Ok(json!({
                    "task_id": "0193a5c0-0000-7000-8000-000000000100",
                    "events": [{
                        "task_id": "0193a5c0-0000-7000-8000-000000000100",
                        "revision": 2,
                        "occurred_at": "2026-11-27T10:00:00.000Z",
                        "actor_kind": "employee",
                        "change": {"type": "task_updated", "fields": ["title"]},
                        "payload_sha256": "0".repeat(64)
                    }]
                })),
                "tasks.checklist.add"
                | "tasks.checklist.check"
                | "tasks.checklist.edit"
                | "tasks.checklist.move" => Ok(json!({
                    "task": sample_task(5),
                    "checklist": sample_steps(),
                    "mutated_step_ids": ["0193a5c0-0000-7000-8000-000000000202"]
                })),
                "tasks.checklist.remove" => Ok(json!({
                    "task": sample_task(6),
                    "checklist": [],
                    "mutated_step_ids": ["0193a5c0-0000-7000-8000-000000000202"]
                })),
                "tasks.update" if self.fail_update_conflict => {
                    let detail = ConflictDetail {
                        expected_revision: 2,
                        current_revision: 4,
                        changed_sections: vec!["title".into()],
                        events_since: vec![ConflictEvent {
                            revision: 3,
                            occurred_at: None,
                            actor_kind: "employee".into(),
                            actor_id: None,
                            change: json!({"type": "task_updated", "fields": ["title"]}),
                        }],
                        events_truncated: false,
                        omitted_events: 0,
                        reread_recommended: false,
                        current_summary: Some(ConflictSummary {
                            key: Some("T-A1".into()),
                            title: "AX Task".into(),
                            status: "in_progress".into(),
                            priority: "high".into(),
                            assignee_id: None,
                            assigned_team_id: None,
                            checklist_total: 3,
                            checklist_done: 1,
                            ac_total: 2,
                            ac_done: 1,
                            dod_total: 0,
                            dod_done: 0,
                            work_steps_total: 1,
                            work_steps_done: 0,
                            comment_count: 0,
                            watcher_count: 0,
                        }),
                    };
                    Err(map_client_error(org_client::ClientError::Api(
                        ApiError::conflict("stale revision", detail),
                    )))
                }
                "tasks.update" => Ok(json!({ "task": sample_task(5) })),
                other => panic!("unexpected RPC: {other}"),
            }
        }
    }

    let run = |office: &mut TransportOffice<AxMock>, args: &[&str]| {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        crate::execute_with_office("agent-os", &owned, office)
    };

    let mut office = TransportOffice(AxMock {
        seen: vec![],
        fail_update_conflict: false,
    });

    // 1. Server-side `--fields` propagation and `shape::conform` with pruned optional sections.
    let out = run(
        &mut office,
        &[
            "task",
            "inspect",
            "--task",
            "T-A1",
            "--fields",
            "task.key,task.title,task.status,task.work_type,task.effort,task.severity,task.revision,checklist",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        office.0.seen.last().unwrap().1["fields"],
        json!(["task", "checklist"])
    );
    assert_eq!(env["data"]["task"]["work_type"], "run");
    assert_eq!(env["data"]["task"]["effort"], 5);
    assert_eq!(env["data"]["task"]["severity"], "major");
    assert!(env["data"].get("body_markdown").is_none());
    assert!(env["data"].get("history").is_none());
    assert_eq!(env["data"]["checklist"].as_array().unwrap().len(), 3);

    // 2. `checklist list --section acceptance --unchecked` keeps true 1-based ordinal (index=2) + full progress.
    let out = run(
        &mut office,
        &[
            "checklist",
            "list",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--unchecked",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(
        office.0.seen.last().unwrap().1["fields"],
        json!(["checklist"])
    );
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["data"]["progress"]["total"], 3);
    assert_eq!(env["data"]["progress"]["done"], 1);
    assert_eq!(env["data"]["progress"]["acceptance"]["total"], 2);
    assert_eq!(env["data"]["progress"]["acceptance"]["done"], 1);
    let steps = env["data"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["index"], 2);
    assert_eq!(steps[0]["step_id"], "0193a5c0-0000-7000-8000-000000000202");

    // 3. `checklist add` repeatable `--text` batch + `--section`, default `required` omitted.
    let out = run(
        &mut office,
        &[
            "checklist",
            "add",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--text",
            "First",
            "--text",
            "Second",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let last_params = &office.0.seen.last().unwrap().1;
    assert_eq!(last_params["steps"].as_array().unwrap().len(), 2);
    assert!(last_params["steps"][0].get("required").is_none());

    // 4. `checklist check` batch 1-based `--index` requires `--if-match`; refuses missing `--if-match` or `--index 0`.
    let before = office.0.seen.len();
    for bad in [
        vec![
            "checklist",
            "check",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "1",
        ],
        vec![
            "checklist",
            "check",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "0",
            "--if-match",
            "4",
        ],
        vec![
            "checklist",
            "check",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "1",
            "--index",
            "1",
            "--if-match",
            "4",
        ],
        vec![
            "checklist",
            "edit",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "1",
            "--if-match",
            "4",
            "--required",
            "--optional",
        ],
        vec![
            "task",
            "update",
            "--task",
            "T-A1",
            "--if-match",
            "4",
            "--body",
            "a",
            "--append-body",
            "b",
        ],
    ] {
        let out = run(&mut office, &bad);
        assert_ne!(out.exit_code, 0, "{bad:?}: {}", out.stdout);
    }
    assert_eq!(
        office.0.seen.len(),
        before,
        "fail-closed validation must not call transport"
    );

    let out = run(
        &mut office,
        &[
            "checklist",
            "check",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "1",
            "--index",
            "2",
            "--if-match",
            "4",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let p = &office.0.seen.last().unwrap().1;
    assert_eq!(p["section"], "acceptance");
    assert_eq!(p["indices"], json!([1, 2]));
    assert_eq!(p["expected_revision"], 4);

    // 5. `checklist edit --optional`, `checklist move --to-section`, `checklist remove` receipts.
    let out = run(
        &mut office,
        &[
            "checklist",
            "edit",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "2",
            "--if-match",
            "4",
            "--optional",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["required"], false);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["data"]["steps"].as_array().unwrap().len(), 1);

    let out = run(
        &mut office,
        &[
            "checklist",
            "move",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "2",
            "--to-section",
            "dod",
            "--position",
            "0",
            "--if-match",
            "5",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(
        office.0.seen.last().unwrap().1["from_section"],
        "acceptance"
    );
    assert_eq!(office.0.seen.last().unwrap().1["section"], "dod");
    assert_eq!(office.0.seen.last().unwrap().1["expected_revision"], 5);

    let out = run(
        &mut office,
        &[
            "checklist",
            "remove",
            "--task",
            "T-A1",
            "--section",
            "acceptance",
            "--index",
            "2",
            "--if-match",
            "5",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        env["data"]["removed_step_id"],
        "0193a5c0-0000-7000-8000-000000000202"
    );

    // 6. `task update` `--work-type`, `--clear-effort`, `--append-body`, and `task history` `change`.
    let out = run(
        &mut office,
        &[
            "task",
            "update",
            "--task",
            "T-A1",
            "--if-match",
            "4",
            "--work-type",
            "run",
            "--clear-effort",
            "--append-body",
            "## Appended",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let p = &office.0.seen.last().unwrap().1;
    assert_eq!(p["work_type"], "run");
    assert_eq!(p["effort"], Value::Null);
    assert_eq!(p["append_body"], "## Appended");

    let out = run(&mut office, &["task", "history", "--task", "T-A1"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["data"][0]["change"]["type"], "task_updated");

    // 7. Stale conflict populates BOTH `error.retry_with.if-match` and `error.conflict`.
    office.0.fail_update_conflict = true;
    let out = run(
        &mut office,
        &[
            "task",
            "update",
            "--task",
            "T-A1",
            "--if-match",
            "2",
            "--title",
            "Stale",
        ],
    );
    assert_ne!(out.exit_code, 0);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["error"]["code"], "conflict");
    assert_eq!(env["error"]["retry_with"]["if-match"], 4);
    assert_eq!(env["error"]["conflict"]["current_revision"], 4);
    assert_eq!(env["error"]["conflict"]["events_since"][0]["revision"], 3);
}

#[test]
fn note_adec3_autobind_standalone_turn40_recall_update_and_legacy_aliases() {
    struct NoteMock {
        seen: Vec<(String, Value)>,
        active_task: Option<String>,
        active_project: Option<String>,
    }

    fn wire_note(id: &str, task_id: Option<&str>, body: Option<&str>) -> Value {
        let mut obj = json!({
            "id": id,
            "task_id": task_id,
            "project_id": "0193a5c0-0000-7000-8000-000000000050",
            "author_id": "0193a5c0-0000-7000-8000-000000000020",
            "revision": 1,
            "kind": "decision",
            "title": "Use FTS5 for task query",
            "why": "Avoid full-table scans on large backlogs",
            "alternatives": "Client-side substring scan",
            "tags": ["search", "shortcut"],
            "created_at": "2026-11-26T00:00:00.000Z",
            "updated_at": "2026-11-26T00:00:00.000Z",
            "editable": true
        });
        if let Some(body) = body {
            obj["body_markdown"] = json!(body);
        }
        obj
    }

    impl OfficeTransport for NoteMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.seen.push((method.to_owned(), params.clone()));
            match method {
                "project.inspect" => Ok(json!({
                    "id": "0193a5c0-0000-7000-8000-000000000050",
                    "number": 1,
                    "key": "P-1",
                    "slug": "core",
                    "name": "Core",
                    "owner_team_id": "0193a5c0-0000-7000-8000-000000000010",
                    "revision": 1
                })),
                "who" => Ok(json!({
                    "members": [{
                        "id": "0193a5c0-0000-7000-8000-000000000020",
                        "handle": "ada",
                        "name": "Ada",
                        "kind": "agent",
                        "owner": false,
                        "agent_status": "active",
                        "role_title": "Engineer",
                        "presence": "online", "revision": 1
                    }]
                })),
                "tasks.notes.add" => {
                    let task_id = params
                        .get("task")
                        .and_then(Value::as_str)
                        .map(|_| "0193a5c0-0000-7000-8000-000000000100");
                    Ok(json!({
                        "note": wire_note("0193a5c0-0000-7000-8000-000000000401", task_id, Some("Full body"))
                    }))
                }
                "tasks.notes.list" => {
                    let fields = params
                        .get("fields")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let wants_body = fields.is_empty()
                        || fields.iter().any(|v| v.as_str() == Some("body_markdown"));
                    let body = wants_body.then_some("HUGE_BODY_NEVER_FETCHED_BY_DEFAULT");
                    Ok(json!({
                        "notes": [
                            wire_note("0193a5c0-0000-7000-8000-000000000401", Some("0193a5c0-0000-7000-8000-000000000100"), body),
                            wire_note("0193a5c0-0000-7000-8000-000000000402", None, body)
                        ],
                        "total": 2,
                        "next_cursor": "2026-11-26T00:00:00.000Z~0193a5c0-0000-7000-8000-000000000402"
                    }))
                }
                "tasks.notes.get" => Ok(json!({
                    "note": wire_note("0193a5c0-0000-7000-8000-000000000401", None, Some("Full body text"))
                })),
                "tasks.notes.update" => Ok(json!({
                    "note": wire_note("0193a5c0-0000-7000-8000-000000000401", None, Some("Updated"))
                })),
                _ => panic!("unexpected RPC: {method}"),
            }
        }

        fn active_task(&self) -> Option<String> {
            self.active_task.clone()
        }

        fn active_project(&self) -> Option<String> {
            self.active_project.clone()
        }
    }

    let run = |office: &mut TransportOffice<NoteMock>, words: &[&str]| {
        let args: Vec<String> = words.iter().map(|s| (*s).to_owned()).collect();
        crate::execute_with_office("agent-os", &args, office)
    };

    let mut office = TransportOffice(NoteMock {
        seen: Vec::new(),
        active_task: Some("T-A1".into()),
        active_project: Some("P-1".into()),
    });

    // 1. Low-friction `note add`: only `--text` required; auto-binds active task from env.
    let out = run(
        &mut office,
        &[
            "note",
            "add",
            "--kind",
            "decision",
            "--title",
            "Use FTS5 for task query",
            "--why",
            "Avoid full-table scans",
            "--alternatives",
            "Substring scan",
            "--tag",
            "search",
            "--tag",
            "shortcut",
            "--text",
            "Details of the FTS5 choice.",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let sent = &office.0.seen.last().unwrap().1;
    assert_eq!(sent["task"], "T-A1");
    assert_eq!(sent["kind"], "decision");
    assert_eq!(sent["title"], "Use FTS5 for task query");
    assert_eq!(sent["why"], "Avoid full-table scans");
    assert_eq!(sent["alternatives"], "Substring scan");
    assert_eq!(sent["tags"], json!(["search", "shortcut"]));

    // 2. `--standalone` skips active task, auto-resolves active project `P-1` -> UUIDv7,
    // and strips `null` `task_id` from output so org-command conforms cleanly.
    let out = run(
        &mut office,
        &["note", "add", "--standalone", "--text", "Cross-task note"],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let sent = &office.0.seen.last().unwrap().1;
    assert!(sent.get("task").is_none(), "{sent}");
    assert_eq!(sent["project_id"], "0193a5c0-0000-7000-8000-000000000050");
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert!(env["data"].get("task_id").is_none(), "{}", out.stdout);

    // 3. Default `note list` omits `body_markdown` server-side (<1 KiB Turn-40 recall) and
    // resolves `--project P-1` and `--author @ada`.
    let out = run(
        &mut office,
        &[
            "note",
            "list",
            "--kind",
            "decision",
            "--project",
            "P-1",
            "--author",
            "@ada",
            "--tag",
            "search",
            "--since",
            "2026-11-26T00:00:00Z",
            "--limit",
            "5",
            "--format",
            "compact",
            "--fields",
            "id,title,why,tags",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(
        out.stdout.len() < 1024,
        "Turn-40 recall too big: {}",
        out.stdout.len()
    );
    assert!(!out.stdout.contains("HUGE_BODY"), "{}", out.stdout);
    let sent = &office.0.seen.last().unwrap().1;
    assert_eq!(sent["project_id"], "0193a5c0-0000-7000-8000-000000000050");
    assert_eq!(sent["author_id"], "0193a5c0-0000-7000-8000-000000000020");
    assert_eq!(sent["kind"], "decision");
    assert_eq!(sent["tag"], "search");
    assert_eq!(sent["fields"], json!(["title", "why", "tags"]));

    // 4. Default `note list` with no `--fields` explicitly requests non-body fields only.
    let out = run(&mut office, &["note", "list", "--kind", "decision"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let sent = &office.0.seen.last().unwrap().1;
    assert_eq!(
        sent["fields"],
        json!(["title", "why", "alternatives", "tags"])
    );
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["meta"]["total"], 2);
    assert!(env["data"][0].get("body_markdown").is_none());

    // 5. `note list --count` returns empty data and `meta.total` with minimal wire fields.
    let out = run(&mut office, &["note", "list", "--count"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["data"], json!([]));
    assert_eq!(env["meta"]["total"], 2);
    assert!(env["meta"].get("next_cursor").is_none());

    // 6. Legacy `task-note get` & `task note get` rewrite to `note inspect` cleanly.
    for line in [
        &[
            "note",
            "inspect",
            "--id",
            "0193a5c0-0000-7000-8000-000000000401",
        ][..],
        &[
            "task-note",
            "get",
            "--id",
            "0193a5c0-0000-7000-8000-000000000401",
        ],
        &[
            "task",
            "note",
            "get",
            "--id",
            "0193a5c0-0000-7000-8000-000000000401",
        ],
    ] {
        let out = run(&mut office, line);
        assert_eq!(out.exit_code, 0, "{line:?}: {}", out.stdout);
        let env: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(env["data"]["body_markdown"], "Full body text");
    }

    // 7. Partial `note update` works without `--text`; empty patch refused.
    let out = run(
        &mut office,
        &[
            "note",
            "update",
            "--id",
            "0193a5c0-0000-7000-8000-000000000401",
            "--if-match",
            "1",
            "--title",
            "Refined title",
            "--tag",
            "verified",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let sent = &office.0.seen.last().unwrap().1;
    assert_eq!(sent["title"], "Refined title");
    assert_eq!(sent["tags"], json!(["verified"]));
    assert!(sent.get("body_markdown").is_none());

    // 8. Refusals: `--private` / `--shared` / `--author` rejected on write; `--standalone` + `--task` refused; empty update refused.
    for bad in [
        &["note", "add", "--text", "x", "--private"][..],
        &["note", "add", "--text", "x", "--shared"],
        &["note", "add", "--text", "x", "--author", "@ada"],
        &[
            "note",
            "add",
            "--text",
            "x",
            "--standalone",
            "--task",
            "T-A1",
        ],
        &["note", "add", "--text", "x", "--standalone", "--checkpoint"],
        &["note", "list", "--count", "--cursor", "c1"],
        &[
            "note",
            "update",
            "--id",
            "0193a5c0-0000-7000-8000-000000000401",
            "--if-match",
            "1",
        ],
    ] {
        let out = run(&mut office, bad);
        assert_ne!(out.exit_code, 0, "{bad:?}: {}", out.stdout);
    }
}

#[test]
fn task_105_and_84_cli_list_defaults_blocking_transitions_and_history_filters() {
    struct BlockingCliMock {
        seen: Vec<(String, Value)>,
    }

    fn blocked_task_json() -> Value {
        json!({
            "id": "0193a5c0-0000-7000-8000-000000000100",
            "office_code": "A",
            "number": 2,
            "key": "T-A2",
            "revision": 3,
            "team_id": "0193a5c0-0000-7000-8000-000000000010",
            "type": "task",
            "title": "Deploy service",
            "status": "blocked",
            "priority": "high",
            "resolution": null,
            "blocked_reason": "Waiting on owner DNS approval",
            "blocked_since": "2026-11-26T10:00:00.000Z",
            "waiting_on_owner": true,
            "dependency_blocked": true,
            "unmet_blocking_dependencies": [{
                "id": "0193a5c0-0000-7000-8000-000000000099",
                "key": "T-A1",
                "title": "Provision DNS",
                "status": "cancelled",
                "cancelled": true
            }],
            "labels": [],
            "reference_files": [],
            "modified_files": [],
            "depends_on": ["0193a5c0-0000-7000-8000-000000000099"],
            "dependents": [],
            "created_by_kind": "employee",
            "updated_by_kind": "employee",
            "checklist_total": 0,
            "checklist_done": 0,
            "comment_count": 0,
            "watcher_count": 0
        })
    }

    impl OfficeTransport for BlockingCliMock {
        fn call_method(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
            self.seen.push((method.to_owned(), params));
            match method {
                "tasks.list" => Ok(json!({ "tasks": [blocked_task_json()], "total": 1 })),
                "tasks.inspect" => Ok(json!({
                    "task": blocked_task_json(),
                    "checklist": [],
                    "comments": [],
                    "attachments": [],
                    "watchers": [],
                    "depends_on_tasks": [],
                    "dependent_tasks": [],
                    "history": []
                })),
                "tasks.transition" => Ok(json!({ "task": blocked_task_json() })),
                "tasks.history" => Ok(json!({
                    "task_id": "0193a5c0-0000-7000-8000-000000000100",
                    "events": [
                        {
                            "task_id": "0193a5c0-0000-7000-8000-000000000100",
                            "revision": 1,
                            "occurred_at": "2026-11-26T09:00:00.000Z",
                            "actor_kind": "employee",
                            "change": { "type": "created" },
                            "payload_sha256": "0".repeat(64)
                        },
                        {
                            "task_id": "0193a5c0-0000-7000-8000-000000000100",
                            "revision": 2,
                            "occurred_at": "2026-11-26T09:30:00.000Z",
                            "actor_kind": "employee",
                            "change": { "type": "status_changed", "from": "todo", "to": "in_progress" },
                            "payload_sha256": "1".repeat(64)
                        },
                        {
                            "task_id": "0193a5c0-0000-7000-8000-000000000100",
                            "revision": 3,
                            "occurred_at": "2026-11-26T10:00:00.000Z",
                            "actor_kind": "employee",
                            "change": {
                                "type": "status_changed",
                                "from": "in_progress",
                                "to": "blocked",
                                "blocked_reason": "Waiting on owner DNS approval",
                                "waiting_on_owner": true
                            },
                            "payload_sha256": "2".repeat(64)
                        }
                    ]
                })),
                other => panic!("unexpected RPC: {other}"),
            }
        }
    }

    let run = |office: &mut TransportOffice<BlockingCliMock>, args: &[&str]| {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        crate::execute_with_office("agent-os", &owned, office)
    };

    let mut office = TransportOffice(BlockingCliMock { seen: vec![] });

    // 1. `task list` defaults to `status_scope = "open"` and surfaces blocking fields.
    let out = run(&mut office, &["task", "list"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let sent = &office.0.seen.last().unwrap().1;
    assert_eq!(sent["status_scope"], "open");
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    let row = &env["data"][0];
    assert_eq!(row["blocked_reason"], "Waiting on owner DNS approval");
    assert_eq!(row["blocked_since"], "2026-11-26T10:00:00.000Z");
    assert_eq!(row["waiting_on_owner"], true);
    assert_eq!(row["dependency_blocked"], true);
    assert_eq!(row["unmet_blocking_dependencies"][0]["key"], "T-A1");
    assert_eq!(row["unmet_blocking_dependencies"][0]["cancelled"], true);

    // 2. `--all`, `--status done`, `--status-scope`, `--done-since`, `--ready`, `--dependency-blocked`.
    let out = run(&mut office, &["task", "list", "--all"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["status_scope"], "all");

    let out = run(&mut office, &["task", "list", "--status", "done"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["status"], "done");
    assert!(office
        .0
        .seen
        .last()
        .unwrap()
        .1
        .get("status_scope")
        .is_none());

    let out = run(
        &mut office,
        &[
            "task",
            "list",
            "--status-scope",
            "open",
            "--done-since",
            "2026-11-20T00:00:00Z",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["status_scope"], "open");
    assert_eq!(
        office.0.seen.last().unwrap().1["done_since"],
        "2026-11-20T00:00:00Z"
    );

    let out = run(&mut office, &["task", "list", "--ready"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["ready"], true);

    let out = run(&mut office, &["task", "list", "--dependency-blocked"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert_eq!(office.0.seen.last().unwrap().1["dependency_blocked"], true);

    // 3. `task inspect` surfaces blocking fields too.
    let out = run(&mut office, &["task", "inspect", "--task", "T-A2"]);
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["data"]["task"]["waiting_on_owner"], true);
    assert_eq!(env["data"]["task"]["dependency_blocked"], true);
    assert_eq!(
        env["data"]["task"]["unmet_blocking_dependencies"][0]["status"],
        "cancelled"
    );

    let out = run(
        &mut office,
        &["task", "transition", "--task", "T-A2", "--status", "done"],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    assert!(office
        .0
        .seen
        .last()
        .unwrap()
        .1
        .get("expected_revision")
        .is_none());

    // 4. `task transition` primary `--reason`, aliases `--blocked-reason` / `--note`, `--waiting-on owner`, `--waiting-on-owner`.
    let out = run(
        &mut office,
        &[
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "blocked",
            "--reason",
            "Waiting on owner DNS approval",
            "--waiting-on",
            "owner",
            "--if-match",
            "2",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let tr = &office.0.seen.last().unwrap().1;
    assert_eq!(tr["blocked_reason"], "Waiting on owner DNS approval");
    assert_eq!(tr["waiting_on_owner"], true);

    let out = run(
        &mut office,
        &[
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "blocked",
            "--blocked-reason",
            "Legacy alias still works",
            "--waiting-on-owner",
            "--if-match",
            "3",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let tr = &office.0.seen.last().unwrap().1;
    assert_eq!(tr["blocked_reason"], "Legacy alias still works");
    assert_eq!(tr["waiting_on_owner"], true);

    let out = run(
        &mut office,
        &[
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "blocked",
            "--note",
            "Note alias for blocked",
            "--waiting-on",
            "none",
            "--if-match",
            "3",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let tr = &office.0.seen.last().unwrap().1;
    assert_eq!(tr["blocked_reason"], "Note alias for blocked");
    assert_eq!(tr["waiting_on_owner"], false);

    let out = run(
        &mut office,
        &[
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "in_progress",
            "--reason",
            "Owner approved DNS",
            "--if-match",
            "3",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let tr = &office.0.seen.last().unwrap().1;
    assert!(tr.get("blocked_reason").is_none());
    assert_eq!(tr["note"], "Owner approved DNS");

    // 5. Fail-closed CLI refusals (zero transport calls!):
    //    - `--blocked-reason` on non-blocked transition refused with actionable hint!
    //    - `--waiting-on owner` on non-blocked transition refused!
    //    - contradictions on `task list` and `task history` refused!
    let before = office.0.seen.len();
    let bad_blocked = run(
        &mut office,
        &[
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "in_progress",
            "--blocked-reason",
            "Should not be silently dropped",
            "--if-match",
            "3",
        ],
    );
    assert_ne!(bad_blocked.exit_code, 0);
    let bad_env: Value = serde_json::from_str(&bad_blocked.stdout).unwrap();
    assert_eq!(bad_env["error"]["code"], "invalid_request");
    assert!(
        bad_env["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("--reason"),
        "expected actionable hint naming --reason: {bad_env}"
    );

    for bad_args in [
        vec![
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "in_progress",
            "--waiting-on",
            "owner",
            "--if-match",
            "3",
        ],
        vec![
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "in_progress",
            "--waiting-on",
            "none",
            "--if-match",
            "3",
        ],
        vec![
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "in_progress",
            "--reason",
            "   \t ",
            "--if-match",
            "3",
        ],
        vec![
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "blocked",
            "--reason",
            "   \n ",
            "--if-match",
            "3",
        ],
        vec![
            "task",
            "transition",
            "--task",
            "T-A2",
            "--status",
            "blocked",
            "--note",
            "   \t ",
            "--if-match",
            "3",
        ],
        vec!["task", "list", "--all", "--status-scope", "open"],
        vec!["task", "list", "--ready", "--dependency-blocked"],
        vec![
            "task",
            "list",
            "--ready",
            "--done-since",
            "2026-11-20T00:00:00Z",
        ],
        vec!["task", "list", "--done-since", "yesterday"],
        vec!["task", "list", "--ready", "--status", "blocked"],
        vec![
            "task",
            "history",
            "--task",
            "T-A2",
            "--event-type",
            "created",
            "--blocks-only",
        ],
    ] {
        let out = run(&mut office, &bad_args);
        assert_ne!(out.exit_code, 0, "{bad_args:?}: {}", out.stdout);
    }
    assert_eq!(
        office.0.seen.len(),
        before,
        "fail-closed CLI checks must never call transport"
    );

    // 6. `task history --event-type status_changed` and `--blocks-only`.
    let out = run(
        &mut office,
        &[
            "task",
            "history",
            "--task",
            "T-A2",
            "--event-type",
            "status_changed",
        ],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(env["data"].as_array().unwrap().len(), 2);

    let out = run(
        &mut office,
        &["task", "history", "--task", "T-A2", "--blocks-only"],
    );
    assert_eq!(out.exit_code, 0, "{}", out.stdout);
    let env: Value = serde_json::from_str(&out.stdout).unwrap();
    let events = env["data"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["change"]["to"], "blocked");
}

#[test]
fn task_list_and_inspect_surface_working_ms() {
    struct WorkingTimeTransport;

    impl OfficeTransport for WorkingTimeTransport {
        fn call_method(&mut self, method: &str, _params: Value) -> Result<Value, Refusal> {
            let row = |id: &str, key: &str, number: u64, working_ms: u64| {
                json!({
                    "id": id,
                    "office_code": "A",
                    "number": number,
                    "key": key,
                    "revision": 1,
                    "team_id": "0193a5c0-0000-7000-8000-000000000010",
                    "type": "task",
                    "title": key,
                    "status": "in_progress",
                    "body_markdown": "body",
                    "priority": "high",
                    "labels": [],
                    "reference_files": [],
                    "modified_files": [],
                    "depends_on": [],
                    "dependents": [],
                    "created_by_kind": "employee",
                    "updated_by_kind": "employee",
                    "checklist_total": 0,
                    "checklist_done": 0,
                    "comment_count": 0,
                    "watcher_count": 0,
                    "working_ms": working_ms
                })
            };
            match method {
                "tasks.list" => Ok(json!({
                    "tasks": [
                        row("0193a5c0-0000-7000-8000-000000000101", "T-A1", 1, 0),
                        row("0193a5c0-0000-7000-8000-000000000102", "T-A2", 2, 15_250)
                    ],
                    "total": 2
                })),
                "tasks.inspect" => Ok(json!({
                    "task": row("0193a5c0-0000-7000-8000-000000000102", "T-A2", 2, 15_250),
                    "checklist": [],
                    "comments": [],
                    "watchers": [],
                    "depends_on_tasks": [],
                    "dependent_tasks": [],
                    "history": []
                })),
                other => panic!("unexpected method {other}"),
            }
        }
    }

    let run = |office: &mut TransportOffice<WorkingTimeTransport>, args: &[&str]| {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        crate::execute_with_office("agent-os", &owned, office)
    };
    let mut office = TransportOffice(WorkingTimeTransport);
    let listed = run(&mut office, &["task", "list"]);
    assert_eq!(listed.exit_code, 0, "{}", listed.stdout);
    let list_env: Value = serde_json::from_str(&listed.stdout).unwrap();
    let rows = list_env["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["working_ms"], json!(0));
    assert_eq!(rows[1]["working_ms"], json!(15_250));

    let inspected = run(&mut office, &["task", "inspect", "--task", "T-A2"]);
    assert_eq!(inspected.exit_code, 0, "{}", inspected.stdout);
    let inspect_env: Value = serde_json::from_str(&inspected.stdout).unwrap();
    assert_eq!(inspect_env["data"]["task"]["working_ms"], json!(15_250));
}
