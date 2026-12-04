//! `msg.send` and `msg.reply` with files through the office's full dispatcher (`TASK-98.2`):
//! a `msg.send` naming files goes as `chat.send` sends it (the bare mailbox binds none), and
//! its files are read with `attachment.*` by the members of its conversation.

use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use org_proto::attachments::{
    AttachmentInspect, AttachmentInspectParams, AttachmentReadChunk, AttachmentReadChunkParams,
    AttachmentUploadBeginParams, AttachmentUploadChunkParams, AttachmentUploadRef,
};
use org_proto::chat::{ChatInboxItem, ChatInboxParams};
use org_proto::msg::{MsgReply, MsgReplyParams, MsgSend, MsgSendParams, SendResult, KIND_MSG};
use org_proto::{ApiError, Call};

fn upload_csv(office: &Office, member: &str, rows: &str) -> String {
    let bytes = format!("name,amount\n{rows}\n").into_bytes();
    let begun = office
        .attachment_upload_begin(
            member,
            AttachmentUploadBeginParams {
                filename: "ledger.csv".into(),
                mime_type: "text/csv".into(),
                byte_count: bytes.len() as u64,
            },
        )
        .unwrap()
        .unwrap();
    let id = begun.upload.upload_id;
    office
        .attachment_upload_chunk(
            member,
            AttachmentUploadChunkParams {
                upload_id: id.clone(),
                offset: 0,
                data_base64: STANDARD.encode(&bytes),
            },
        )
        .unwrap()
        .unwrap();
    office
        .attachment_upload_commit(
            member,
            AttachmentUploadRef {
                upload_id: id.clone(),
            },
        )
        .unwrap()
        .unwrap();
    id
}

fn answer<C: Call>(
    fx: &LiveOfficeFixture,
    member: &str,
    via_grant: bool,
    params: &C::Params,
) -> Result<C::Result, ApiError> {
    let request = Request::new::<C>(7, params).unwrap();
    match fx
        .shared
        .answer_for_test(&request, member, via_grant)
        .outcome
    {
        Outcome::Result(value) => Ok(serde_json::from_value(value).unwrap()),
        Outcome::Error(error) => Err(error),
    }
}

fn send_params(id: String, body: &str, files: Vec<String>) -> MsgSendParams {
    MsgSendParams {
        id,
        to: "owner".into(),
        kind: KIND_MSG.into(),
        priority: None,
        subject: None,
        body: body.into(),
        meta: Meta::new(),
        reply_to: None,
        attachment_ids: files,
    }
}

fn files_in_inbox(fx: &LiveOfficeFixture, member: &str) -> Vec<ChatInboxItem> {
    let params = ChatInboxParams {
        include_all: true,
        has_file: Some(true),
        ..Default::default()
    };
    fx.office.chat_inbox(member, params).unwrap().unwrap().items
}

#[test]
fn msg_send_and_reply_with_attachments_go_as_chat_sends_through_the_dispatcher() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let fx = LiveOfficeFixture::start();
    let file = upload_csv(&fx.office, &fx.hr_id, "rent,1200");
    let params = send_params(uuidv7(3001), "", vec![file]);
    let sent: SendResult = answer::<MsgSend>(&fx, &fx.hr_id, false, &params).unwrap();
    // The exact retry is answered once, with the same result.
    let again = answer::<MsgSend>(&fx, &fx.hr_id, false, &params).unwrap();
    assert_eq!(again, sent);
    // Without files `msg.send` still refuses an empty body and delivers plain text normally.
    let silent = send_params(uuidv7(3002), " \n", Vec::new());
    let refused = answer::<MsgSend>(&fx, &fx.hr_id, false, &silent).unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidRequest);
    let spoken = send_params(uuidv7(3003), "plain words", Vec::new());
    answer::<MsgSend>(&fx, &fx.hr_id, false, &spoken).unwrap();

    let inbox = files_in_inbox(&fx, &fx.owner_id);
    assert_eq!(inbox.len(), 1, "only the message with a file: {inbox:?}");
    assert_eq!(inbox[0].id, sent.id);
    let file_id = inbox[0].attachments[0].id.clone();
    assert_eq!(inbox[0].attachments[0].mime_type, "text/csv");
    for (member, via_grant) in [(&fx.owner_id, true), (&fx.hr_id, false)] {
        let inspected = answer::<AttachmentInspect>(
            &fx,
            member,
            via_grant,
            &AttachmentInspectParams {
                attachment_id: file_id.clone(),
            },
        )
        .unwrap();
        assert_eq!(inspected.attachment.filename, "ledger.csv");
        let chunk = answer::<AttachmentReadChunk>(
            &fx,
            member,
            via_grant,
            &AttachmentReadChunkParams {
                attachment_id: file_id.clone(),
                offset: 0,
                max_bytes: None,
            },
        )
        .unwrap();
        assert_eq!(
            STANDARD.decode(chunk.data_base64).unwrap(),
            b"name,amount\nrent,1200\n"
        );
    }

    // The owner replies with a file only, over `msg.reply` on the host channel.
    let reply_file = upload_csv(&fx.office, &fx.owner_id, "paid,1200");
    let reply = MsgReplyParams {
        id: uuidv7(3004),
        to_id: sent.id.clone(),
        also_in_channel: false,
        priority: None,
        subject: None,
        body: String::new(),
        meta: Meta::new(),
        attachment_ids: vec![reply_file],
    };
    let replied: SendResult = answer::<MsgReply>(&fx, &fx.owner_id, true, &reply).unwrap();
    let hr_inbox = files_in_inbox(&fx, &fx.hr_id);
    let item = hr_inbox.iter().find(|i| i.id == replied.id).unwrap();
    assert_eq!(item.attachments.len(), 1);
    assert_eq!(item.attachments[0].uploaded_by_employee_id, fx.owner_id);
}

#[test]
fn plain_msg_send_to_resumed_agent_enqueues_wake_through_dispatcher() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let fx = LiveOfficeFixture::start();
    let team_id = fx.office.org_snapshot().unwrap().teams[0].id.clone();
    let agent_id = uuidv7(3099);
    let hire_req = Request::new::<org_proto::hiring::HrHire>(
        3100,
        &org_proto::hiring::HrHireParams {
            command_id: uuidv7(3100),
            request_id: uuidv7(3098),
            employee_id: agent_id.clone(),
            home_team_id: team_id,
            role_id: None,
            proposal: org_proto::hiring::HireProposalWire {
                name: "Lead Agy".into(),
                handle: "lead-agy".into(),
                title_in_team: Some("Lead".into()),
                ..Default::default()
            },
            reason: "wake regression test".into(),
        },
    )
    .unwrap();
    let hired = fx.shared.answer_for_test(&hire_req, &fx.owner_id, true);
    assert!(
        matches!(hired.outcome, Outcome::Result(_)),
        "hire failed: {hired:?}"
    );

    // Pause then resume through the dispatcher's hiring RPC path.
    for (seed, paused) in [(3101, true), (3102, false)] {
        let expected_version = fx
            .office
            .load_employee(&agent_id)
            .unwrap()
            .unwrap()
            .meta
            .revision;
        let req = Request::new::<org_proto::hiring::AgentSetStatus>(
            seed as u64,
            &org_proto::hiring::AgentSetStatusParams {
                command_id: uuidv7(seed),
                member_id: agent_id.clone(),
                expected_version,
                paused,
            },
        )
        .unwrap();
        let resp = fx.shared.answer_for_test(&req, &fx.owner_id, true);
        assert!(
            matches!(resp.outcome, Outcome::Result(_)),
            "status change failed: {resp:?}"
        );
    }

    // A plain `msg.send` (no attachments) to the resumed agent must route through `ChatService`
    // and enqueue a durable wake rather than bypassing `wake_bridge` via bare `Mailbox::send`.
    let dm = MsgSendParams {
        id: uuidv7(3103),
        to: agent_id.clone(),
        kind: KIND_MSG.into(),
        priority: None,
        subject: None,
        body: "please pick up the task".into(),
        meta: Meta::new(),
        reply_to: None,
        attachment_ids: Vec::new(),
    };
    let sent: SendResult = answer::<MsgSend>(&fx, &fx.owner_id, true, &dm).unwrap();
    let wakes = fx
        .sessions
        .store()
        .read_pending_wakes(&agent_id)
        .unwrap()
        .expect("wake persisted for resumed agent");
    assert!(
        wakes.items.iter().any(|item| item.source_id == sent.id),
        "plain msg.send must enqueue a wake for the resumed agent: {wakes:?}"
    );
}

#[test]
fn agent_reads_dm_attachment_and_downloads_through_agent_os() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let fx = LiveOfficeFixture::start();
    let team_id = fx.office.org_snapshot().unwrap().teams[0].id.clone();

    let hire = |seed: u16, name: &str, handle: &str| {
        let employee_id = uuidv7(seed);
        let req = Request::new::<org_proto::hiring::HrHire>(
            seed as u64,
            &org_proto::hiring::HrHireParams {
                command_id: uuidv7(seed + 100),
                request_id: uuidv7(seed + 200),
                employee_id: employee_id.clone(),
                home_team_id: team_id.clone(),
                role_id: None,
                proposal: org_proto::hiring::HireProposalWire {
                    name: name.into(),
                    handle: handle.into(),
                    title_in_team: Some("Engineer".into()),
                    ..Default::default()
                },
                reason: "TASK-405 attachment fetch test".into(),
            },
        )
        .unwrap();
        let resp = fx.shared.answer_for_test(&req, &fx.owner_id, true);
        assert!(matches!(resp.outcome, Outcome::Result(_)), "{resp:?}");
        employee_id
    };

    let vega_id = hire(3201, "Vega", "vega");
    let bystander_id = hire(3202, "Bystander", "bystander");

    // Owner uploads two files and sends a DM to Vega via chat.send (also covers message list paging).
    let staged_1 = upload_csv(&fx.office, &fx.owner_id, "image_test,42");
    let staged_2 = upload_csv(&fx.office, &fx.owner_id, "second_file,99");
    let dm_sent: org_proto::chat::ChatSendResult = answer::<org_proto::chat::ChatSend>(
        &fx,
        &fx.owner_id,
        true,
        &org_proto::chat::ChatSendParams {
            id: uuidv7(3501),
            to: vega_id.clone(),
            kind: KIND_MSG.into(),
            priority: None,
            subject: None,
            body: "Here are the CSVs".into(),
            meta: Meta::new(),
            reply_to: None,
            also_in_channel: false,
            reason: None,
            attachment_ids: vec![staged_1, staged_2],
        },
    )
    .unwrap();

    struct AgentTransport<'a> {
        fx: &'a LiveOfficeFixture,
        member_id: &'a str,
        next_id: u64,
    }
    impl org_agent_cli::OfficeTransport for AgentTransport<'_> {
        fn call_method(
            &mut self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, org_agent_cli::Refusal> {
            self.next_id += 1;
            let req = Request {
                id: self.next_id,
                method: method.to_owned(),
                params,
                principal: None,
            };
            match self
                .fx
                .shared
                .answer_for_test(&req, self.member_id, false)
                .outcome
            {
                Outcome::Result(v) => Ok(v),
                Outcome::Error(err) => Err(org_agent_cli::Refusal::new(err.code, err.message, "")),
            }
        }
        fn caller_member_id(&self) -> Option<String> {
            Some(self.member_id.to_owned())
        }
    }

    let run_as = |member_id: &str, args: &[&str]| {
        let mut transport = org_agent_cli::TransportOffice(AgentTransport {
            fx: &fx,
            member_id,
            next_id: 1,
        });
        let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let out = org_agent_cli::execute_with_office("agent-os", &owned, &mut transport);
        let env: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        (out.exit_code, env)
    };

    // 1. Recipient reads the DM through `agent-os msg read --id` and gets attachment metadata + id.
    let (code, read_env) = run_as(&vega_id, &["msg", "read", "--id", &dm_sent.id]);
    assert_eq!(code, 0, "{read_env}");
    let attachments = read_env["data"]["attachments"]
        .as_array()
        .expect("msg read must include attachments");
    assert_eq!(attachments.len(), 2, "{read_env}");
    let att_id = attachments[0]["id"].as_str().unwrap().to_owned();
    let att2_id = attachments[1]["id"].as_str().unwrap().to_owned();
    assert_eq!(attachments[0]["filename"], "ledger.csv");
    assert_eq!(attachments[0]["mime_type"], "text/csv");
    assert_eq!(
        attachments[0]["byte_count"],
        b"name,amount\nimage_test,42\n".len() as u64
    );

    // 2. `agent-os msg list --conversation` also exposes the attachment metadata alongside count.
    let (code, list_env) = run_as(
        &vega_id,
        &["msg", "list", "--conversation", &dm_sent.conversation_id],
    );
    assert_eq!(code, 0, "{list_env}");
    assert_eq!(list_env["data"][0]["attachment_count"], 2);
    assert_eq!(list_env["data"][0]["attachments"][0]["id"], att_id);

    // 3. `agent-os file list --scope message --message <msg_id>` lists and paginates message files.
    let (code, page1) = run_as(
        &vega_id,
        &[
            "file",
            "list",
            "--scope",
            "message",
            "--message",
            &dm_sent.id,
            "--limit",
            "1",
        ],
    );
    assert_eq!(code, 0, "{page1}");
    assert_eq!(page1["data"].as_array().unwrap().len(), 1, "{page1}");
    let first_id = page1["data"][0]["id"].as_str().unwrap().to_owned();
    let cursor = page1["meta"]["next_cursor"]
        .as_str()
        .expect("page 1 must emit next_cursor")
        .to_owned();
    let (code, page2) = run_as(
        &vega_id,
        &[
            "file",
            "list",
            "--scope",
            "message",
            "--message",
            &dm_sent.id,
            "--limit",
            "1",
            "--cursor",
            &cursor,
        ],
    );
    assert_eq!(code, 0, "{page2}");
    assert_eq!(page2["data"].as_array().unwrap().len(), 1, "{page2}");
    assert!(page2["meta"]["next_cursor"].is_null(), "{page2}");
    let mut listed = vec![
        first_id,
        page2["data"][0]["id"].as_str().unwrap().to_owned(),
    ];
    listed.sort();
    let mut expected = vec![att_id.clone(), att2_id];
    expected.sort();
    assert_eq!(listed, expected);

    // 4. `agent-os file inspect --id` and attachment chunk download both succeed for the recipient.
    let (code, inspect_env) = run_as(&vega_id, &["file", "inspect", "--id", &att_id]);
    assert_eq!(code, 0, "{inspect_env}");
    assert_eq!(inspect_env["data"]["filename"], "ledger.csv");
    let chunk = answer::<AttachmentReadChunk>(
        &fx,
        &vega_id,
        false,
        &AttachmentReadChunkParams {
            attachment_id: att_id.clone(),
            offset: 0,
            max_bytes: None,
        },
    )
    .unwrap();
    assert_eq!(
        STANDARD.decode(chunk.data_base64).unwrap(),
        b"name,amount\nimage_test,42\n"
    );

    // 5. A bystander who is NOT in the DM is refused on msg read, file list, file inspect, and download.
    let (code, env) = run_as(&bystander_id, &["msg", "read", "--id", &dm_sent.id]);
    assert_ne!(code, 0, "bystander must not read DM: {env}");
    let (code, env) = run_as(
        &bystander_id,
        &[
            "file",
            "list",
            "--scope",
            "message",
            "--message",
            &dm_sent.id,
        ],
    );
    assert_ne!(code, 0, "bystander must not list DM files: {env}");
    assert_eq!(env["error"]["code"], "not_found");
    let (code, env) = run_as(&bystander_id, &["file", "inspect", "--id", &att_id]);
    assert_ne!(code, 0, "bystander must not inspect DM file: {env}");
    assert_eq!(env["error"]["code"], "not_found");
    let err = answer::<AttachmentReadChunk>(
        &fx,
        &bystander_id,
        false,
        &AttachmentReadChunkParams {
            attachment_id: att_id,
            offset: 0,
            max_bytes: None,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}
