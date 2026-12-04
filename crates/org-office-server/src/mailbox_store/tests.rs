//! The owner Inbox over a real office on both engines (`TASK-98.2`): items carry their
//! message's files, `has:image` / `has:file` filter them (counts never), and the inline Reply
//! and Deny actions take files, as calls the office accepts unchanged.

use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use org_office::{EngineChoice, TestOffice};
use org_proto::ask::{AskOption, AskQuestion, AskQuestionType, ChatAnswerParams, ChatAskParams};
use org_proto::attachments::{
    AttachmentUploadBeginParams, AttachmentUploadChunkParams, AttachmentUploadRef,
};
use org_proto::chat::{ChatMessagesParams, ChatSendParams};
use org_proto::inbox::{ActionInput, InboxListParams, InboxListResult};
use org_proto::msg::MsgReplyParams;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};

/// A 1x1 PNG.
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

static NEXT: AtomicU64 = AtomicU64::new(1);

fn uuid() -> String {
    let n = NEXT.fetch_add(1, Ordering::Relaxed) + 9_000;
    let ms = org_office::organization_family::testkit::CREATION_AT.0 + n;
    let mut b = [0u8; 16];
    b[0..6].copy_from_slice(&ms.to_be_bytes()[2..8]);
    b[6] = 0x70 | ((n >> 8) as u8 & 0x0f);
    b[7] = (n & 0xff) as u8;
    b[8] = 0x80;
    b[15] = (n & 0xff) as u8;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn upload(office: &Office, member: &str, filename: &str, mime: &str, bytes: &[u8]) -> String {
    let begun = office
        .attachment_upload_begin(
            member,
            AttachmentUploadBeginParams {
                filename: filename.into(),
                mime_type: mime.into(),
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
                data_base64: STANDARD.encode(bytes),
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

fn png(office: &Office, member: &str) -> String {
    upload(
        office,
        member,
        "shot.png",
        "image/png",
        &STANDARD.decode(PNG).unwrap(),
    )
}

fn hr(office: &Office) -> String {
    let snapshot = office.org_snapshot().unwrap();
    let hr = snapshot
        .members
        .iter()
        .find(|m| m.handle.as_deref() == Some("hr"));
    hr.expect("seeded hr agent").id.clone()
}

fn list(hq: &crate::inbox::Hq, has_image: Option<bool>, has_file: Option<bool>) -> InboxListResult {
    hq.list(InboxListParams {
        state: InboxState::Open,
        kinds: None,
        project: None,
        team: None,
        cursor: None,
        limit: Some(100),
        has_image,
        has_file,
    })
    .unwrap()
}

fn refs(page: &InboxListResult, source: &[&str]) -> Vec<String> {
    let mut refs: Vec<String> = page
        .items
        .iter()
        .filter(|i| source.contains(&i.source.as_str()))
        .map(|i| i.reference.clone())
        .collect();
    refs.sort();
    refs
}

/// The one `call` action labelled `label`: its op, params and input.
fn call_action<'a>(
    item: &'a InboxItem,
    label: &str,
) -> (&'a str, &'a Map<String, Value>, Option<&'a ActionInput>) {
    item.actions
        .iter()
        .find_map(|action| match action {
            Action::Call {
                label: l,
                op,
                params,
                input,
                ..
            } if l == label => Some((op.as_str(), params, input.as_ref())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {label} action: {:?}", item.actions))
}

fn takes_files(input: &ActionInput) -> bool {
    input.attachments_field.as_deref() == Some("attachment_ids") && input.max_attachments == 10
}

/// What a client sends for an inline action: its params, a fresh id where asked, the typed
/// input and files.
fn filled<T: serde::de::DeserializeOwned>(params: &Map<String, Value>, extra: Value) -> T {
    let mut all = params.clone();
    all.extend(extra.as_object().unwrap().clone());
    serde_json::from_value(Value::Object(all)).unwrap()
}

fn ask(office: &Office, hr: &str, approval: bool) -> String {
    let question = if approval {
        AskQuestion {
            id: "decision".into(),
            question_type: AskQuestionType::Choice,
            prompt: "Approve the release?".into(),
            options: ["approve", "reject"]
                .map(|id| AskOption {
                    id: id.into(),
                    label: id.into(),
                    description: None,
                })
                .to_vec(),
            allow_multiple: false,
            default_value: None,
            optional: false,
        }
    } else {
        AskQuestion {
            id: "q".into(),
            question_type: AskQuestionType::FreeText,
            prompt: "Which logo?".into(),
            options: Vec::new(),
            allow_multiple: false,
            default_value: None,
            optional: false,
        }
    };
    let params = ChatAskParams {
        id: uuid(),
        to: "owner".into(),
        body: None,
        subject: None,
        recommendation: None,
        questions: vec![question],
        required: false,
        wait_ms: None,
        hold_ms: None,
        blocks: None,
        approval,
        addressed_to: None,
        meta: Default::default(),
        attachment_ids: Vec::new(),
    };
    office.msg_ask(hr, params).unwrap().unwrap().result.ask_id
}

#[test]
fn owner_inbox_items_carry_files_filter_by_has_and_answer_inline_with_files() {
    for engine in [
        EngineChoice::Memory,
        EngineChoice::Sqlite(org_office_sqlite::sqlite_backend()),
    ] {
        let office = Arc::new(Office::for_test(TestOffice {
            engine: engine.clone(),
        }));
        let owner = office.owner_member_id().to_owned();
        let hr = hr(&office);
        let hq = crate::office_runtime::hq_inbox(Arc::clone(&office)).unwrap();
        let files = vec![
            png(&office, &hr),
            upload(&office, &hr, "brief.md", "text/markdown", b"# Brief\n"),
        ];
        let sent = office
            .chat_send(
                &hr,
                ChatSendParams {
                    id: uuid(),
                    to: "owner".into(),
                    kind: "handoff".into(),
                    priority: None,
                    subject: Some("Mock-ups".into()),
                    body: String::new(),
                    meta: Default::default(),
                    reply_to: None,
                    also_in_channel: false,
                    reason: None,
                    attachment_ids: files,
                },
            )
            .unwrap()
            .unwrap();
        let approval = ask(&office, &hr, true);
        let question = ask(&office, &hr, false);

        let all = list(&hq, None, None);
        let message_ref = format!("{}:msg:{}", office.info().office_id, sent.result.id);
        let item = all
            .items
            .iter()
            .find(|i| i.reference == message_ref)
            .unwrap();
        assert_eq!(item.attachments.len(), 2, "{engine:?}");
        assert_eq!(item.attachments[0].mime_type, "image/png");
        assert_eq!(item.attachments[1].filename, "brief.md");
        // Filters shape the page, never the counts.
        let mine = ["mailbox", "approval", "ask"];
        let images = list(&hq, Some(true), None);
        assert_eq!(refs(&images, &mine), vec![message_ref.clone()]);
        assert_eq!(images.counts, all.counts);
        assert_eq!(
            refs(&list(&hq, None, Some(true)), &mine),
            vec![message_ref.clone()]
        );
        let plain = refs(&list(&hq, Some(false), Some(false)), &mine);
        assert_eq!(plain.len(), 2);
        assert!(!plain.contains(&message_ref));

        // Reply inline with a file: the action's params are a valid `msg.reply`.
        let (op, params, input) = call_action(item, "Reply");
        assert_eq!(op, "msg.reply");
        let input = input.unwrap();
        assert!(takes_files(input) && !input.required, "{input:?}");
        let reply: MsgReplyParams = filled(
            params,
            json!({"id": uuid(), "body": "", "attachment_ids": [png(&office, &owner)]}),
        );
        office.chat_reply(&owner, reply).unwrap().unwrap();
        let seen = office
            .chat_messages(
                &hr,
                ChatMessagesParams {
                    conversation: Some(sent.result.conversation_id.clone()),
                    has_image: Some(true),
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(seen.messages.len(), 2, "{engine:?}");

        // Deny an approval inline, saying why with a file.
        let approval_item = all
            .items
            .iter()
            .find(|i| i.reference.ends_with(&approval))
            .unwrap();
        assert_eq!(approval_item.kind, InboxKind::Approval);
        assert_eq!(approval_item.member_name.as_deref(), Some("HR"));
        let (op, params, input) = call_action(approval_item, "Approve");
        assert_eq!(
            (op, params["option_id"].as_str()),
            ("chat.answer", Some("approve"))
        );
        assert!(input.is_none());
        let (op, params, input) = call_action(approval_item, "Deny");
        assert_eq!(
            (op, params["option_id"].as_str()),
            ("chat.answer", Some("reject"))
        );
        assert!(takes_files(input.unwrap()));
        let deny: ChatAnswerParams = filled(
            params,
            json!({"text": "Not this week", "attachment_ids": [png(&office, &owner)]}),
        );
        let answered = office.chat_answer(&owner, deny).unwrap().unwrap();
        assert_eq!(answered.result.answer.attachments.len(), 1);
        assert_eq!(
            answered.result.answer.text.as_deref(),
            Some("Not this week")
        );

        // A one-question free-text ask is answered inline too; its text is required.
        let question_item = all
            .items
            .iter()
            .find(|i| i.reference.ends_with(&question))
            .unwrap();
        let (op, params, input) = call_action(question_item, "Reply");
        assert_eq!(op, "chat.answer");
        assert!(input.unwrap().required && takes_files(input.unwrap()));
        let reply: ChatAnswerParams = filled(params, json!({"text": "The round one"}));
        office.chat_answer(&owner, reply).unwrap().unwrap();

        let after = list(&hq, None, None);
        for answered in [&approval, &question] {
            assert!(!after
                .items
                .iter()
                .any(|i| i.reference.ends_with(answered.as_str())));
        }
    }
}

#[test]
fn required_ask_has_a_cutoff_and_can_be_dismissed_after_it() {
    use org_mailbox::{Mailbox, NoMessageEvents, OfficeIdentity};
    use org_proto::msg::{MsgDone, MsgDoneParams};
    use org_proto::Request;

    for engine in [
        EngineChoice::Memory,
        EngineChoice::Sqlite(org_office_sqlite::sqlite_backend()),
    ] {
        let office = Arc::new(Office::for_test(TestOffice { engine }));
        let owner = office.owner_member_id().to_owned();
        let sender = hr(&office);
        let office_id = &office.info().office_id;
        let ask_id = office
            .msg_ask(
                &sender,
                ChatAskParams {
                    id: uuid(),
                    to: "owner".into(),
                    body: None,
                    subject: None,
                    recommendation: None,
                    questions: vec![AskQuestion {
                        id: "decision".into(),
                        question_type: AskQuestionType::Choice,
                        prompt: "Choose a release plan".into(),
                        options: vec![AskOption {
                            id: "option-a".into(),
                            label: "Plan A".into(),
                            description: Some("Preferred plan".into()),
                        }],
                        allow_multiple: false,
                        default_value: Some("option-a".into()),
                        optional: false,
                    }],
                    required: true,
                    wait_ms: Some(1000),
                    hold_ms: None,
                    blocks: None,
                    approval: false,
                    addressed_to: None,
                    meta: Default::default(),
                    attachment_ids: Vec::new(),
                },
            )
            .unwrap()
            .unwrap()
            .result
            .ask_id;

        let entry = office
            .open_owner_inbox_entries(100)
            .unwrap()
            .into_iter()
            .find(|e| e.header.id == ask_id)
            .unwrap();
        let wait = org_office::parse_rfc3339_ms(&entry.card.as_ref().unwrap().wait_until).unwrap();
        let cutoff = entry
            .card
            .as_ref()
            .unwrap()
            .inbox_cutoff_ms(&entry.header.created_at)
            .unwrap();
        assert!(cutoff > wait);
        assert!(!build_inbox_item(office_id, entry.clone(), wait).dismissable);
        let item = build_inbox_item(office_id, entry.clone(), cutoff - 1);
        assert!(!item.dismissable);
        assert_eq!(item.expires_at_ms, Some(cutoff));
        assert_eq!(item.recommendation, None);
        assert_eq!(
            item.options.as_ref().unwrap()[0],
            InboxOption {
                id: "option-a".into(),
                label: "Plan A".into(),
                description: Some("Preferred plan".into()),
                is_default: true,
            }
        );
        assert_eq!(
            item.questions.as_ref().unwrap(),
            &entry.card.as_ref().unwrap().questions
        );
        let mut approval_entry = entry.clone();
        let card = approval_entry.card.as_mut().unwrap();
        card.approval = true;
        card.questions[0].question_type = AskQuestionType::YesNo;
        assert_eq!(
            build_inbox_item(office_id, approval_entry.clone(), cutoff - 1)
                .actions
                .len(),
            3
        );
        assert_eq!(
            build_inbox_item(office_id, approval_entry, cutoff)
                .actions
                .len(),
            1
        );
        let mut multiple_entry = entry.clone();
        let card = multiple_entry.card.as_mut().unwrap();
        card.questions.push(AskQuestion {
            id: "why".into(),
            question_type: AskQuestionType::FreeText,
            prompt: "Explain".into(),
            options: vec![],
            allow_multiple: false,
            default_value: None,
            optional: false,
        });
        let multiple = build_inbox_item(office_id, multiple_entry, cutoff);
        assert!(multiple.dismissable);
        assert_eq!(multiple.questions.unwrap().len(), 2);
        assert_eq!(multiple.actions.len(), 1);
        let at_cutoff = build_inbox_item(office_id, entry.clone(), cutoff);
        assert!(at_cutoff.dismissable);
        assert_eq!(at_cutoff.expires_at_ms, Some(cutoff));
        assert!(build_inbox_item(office_id, entry, cutoff + 1).dismissable);

        let hq = crate::office_runtime::hq_inbox(Arc::clone(&office)).unwrap();
        assert!(list(&hq, None, None)
            .items
            .iter()
            .any(|row| row.reference == item.reference));

        // While the sender may be suspended, reject direct msg.done as well.
        // At timeout, inbox dismissal is safe: the sender independently resumes.
        struct FixedClock(AtomicU64);
        impl org_mailbox::Clock for FixedClock {
            fn now_ms(&self) -> u64 {
                self.0.load(Ordering::Relaxed)
            }
        }
        let clock = Arc::new(FixedClock(AtomicU64::new(wait)));
        let store = Arc::new(OfficeMailboxStore::new(Arc::clone(&office)));
        let mailbox = Mailbox::with_triage(
            store.clone(),
            store,
            Arc::new(crate::directory::OfficeDirectory::of(Arc::clone(&office))),
            OfficeIdentity {
                office_id: office_id.clone(),
                incarnation: office.journal_incarnation().to_owned(),
                is_hq: true,
            },
            clock.clone(),
            Arc::new(NoMessageEvents),
        )
        .unwrap();
        let done = Request::new::<MsgDone>(
            1,
            &MsgDoneParams {
                id: ask_id.clone(),
                note: None,
            },
        )
        .unwrap();
        let early = crate::msg_calls::answer(&done, Some(&mailbox), Some(&owner), true).unwrap();
        assert!(matches!(early.outcome, org_proto::Outcome::Error(_)));
        clock.0.store(cutoff, Ordering::Relaxed);
        let result = crate::msg_calls::answer(&done, Some(&mailbox), Some(&owner), true)
            .unwrap()
            .into_result::<MsgDone>()
            .unwrap();
        assert_eq!(result.id, ask_id);
        assert!(!list(&hq, None, None)
            .items
            .iter()
            .any(|row| row.reference == item.reference));
    }
}

#[test]
fn plain_chat_excluded_before_limit_in_sqlite_and_memory_while_actionable_and_announcements_stay() {
    for engine in [
        EngineChoice::Memory,
        EngineChoice::Sqlite(org_office_sqlite::sqlite_backend()),
    ] {
        let office = Arc::new(Office::for_test(TestOffice {
            engine: engine.clone(),
        }));
        let owner = office.owner_member_id().to_owned();
        let hr = hr(&office);
        let hq = crate::office_runtime::hq_inbox(Arc::clone(&office)).unwrap();

        // Seed actionable items first (older than >100 plain chat messages to test LIMIT pushdown).
        let ask_id = ask(&office, &hr, false);
        let handoff_id = uuid();
        let announcement_id = uuid();
        let notice_id = uuid();
        for (id, kind, subj) in [
            (&handoff_id, "handoff", "Handoff ready"),
            (&announcement_id, "announcement", "Release notice"),
            (&notice_id, "blocker", "Blocked on review"),
        ] {
            office
                .chat_send(
                    &hr,
                    ChatSendParams {
                        id: id.clone(),
                        to: "owner".into(),
                        kind: kind.into(),
                        priority: None,
                        subject: Some(subj.into()),
                        body: "needs attention".into(),
                        meta: Default::default(),
                        reply_to: None,
                        also_in_channel: false,
                        reason: (kind == "announcement").then(|| "release".into()),
                        attachment_ids: Vec::new(),
                    },
                )
                .unwrap()
                .unwrap();
        }

        // Flood >100 newer unread plain chat messages (`msg`, `reply`, `info`).
        let mut plain_ids = Vec::new();
        for i in 0..105 {
            let id = uuid();
            let kind = org_proto::msg::PLAIN_CHAT_KINDS[i % org_proto::msg::PLAIN_CHAT_KINDS.len()];
            office
                .chat_send(
                    &hr,
                    ChatSendParams {
                        id: id.clone(),
                        to: "owner".into(),
                        kind: kind.into(),
                        priority: None,
                        subject: Some(format!("chatter {i}")),
                        body: "plain chat".into(),
                        meta: Default::default(),
                        reply_to: None,
                        also_in_channel: false,
                        reason: None,
                        attachment_ids: Vec::new(),
                    },
                )
                .unwrap()
                .unwrap();
            plain_ids.push(id);
        }

        // Browser Inbox must exclude all 105 plain chat messages BEFORE LIMIT 100 and still show all 4 real items.
        let inbox = list(&hq, None, None);
        let inbox_refs: Vec<_> = inbox.items.iter().map(|i| i.reference.as_str()).collect();
        assert_eq!(inbox.items.len(), 4, "{engine:?}: {inbox_refs:?}");
        assert_eq!(inbox.counts.total, 4, "{engine:?}");
        for expected in [&ask_id, &handoff_id, &announcement_id, &notice_id] {
            assert!(
                inbox_refs.iter().any(|r| r.ends_with(expected.as_str())),
                "{engine:?}: missing {expected} in {inbox_refs:?}"
            );
        }

        // Agent-style `chat.inbox` (`exclude_plain_chat: false`) still returns plain chat unchanged.
        let raw_inbox = office
            .chat_inbox(
                &owner,
                org_proto::chat::ChatInboxParams {
                    limit: Some(50),
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(raw_inbox.items.len(), 50, "{engine:?}");
        assert!(raw_inbox
            .items
            .iter()
            .any(|i| org_proto::msg::is_plain_chat_kind(&i.kind)));

        // Snooze one plain chat message and one handoff; browser snoozed view (`exclude_plain_chat: true`)
        // and its `snoozed_snapshot` must exclude the plain chat message while preserving the handoff.
        let snooze_at = "2099-01-01T00:00:00.000Z".to_owned();
        for id in [&plain_ids[0], &handoff_id] {
            office
                .mailbox_defer_local(org_office::LocalTransitionInput {
                    id: id.clone(),
                    to_member_id: org_store::Id::parse(&owner).unwrap(),
                    state: org_proto::msg::MessageLifecycleState::Snoozed,
                    snoozed_until: Some(snooze_at.clone()),
                    snooze_after_task: false,
                    reason: None,
                    now_utc: "2026-12-04T00:00:00.000Z".into(),
                    owner_office_id: org_store::Id::parse(&office.info().office_id).unwrap(),
                    origin_incarnation: String::new(),
                    org_position: org_proto::org::Position::default(),
                    expired_waiting_person: false,
                })
                .unwrap()
                .unwrap();
        }
        let agent_snoozed = office
            .chat_inbox(
                &owner,
                org_proto::chat::ChatInboxParams {
                    state: Some(org_proto::msg::MessageLifecycleState::Snoozed),
                    exclude_plain_chat: false,
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(agent_snoozed.items.len(), 2, "{engine:?}");

        let browser_snoozed = office
            .chat_inbox(
                &owner,
                org_proto::chat::ChatInboxParams {
                    state: Some(org_proto::msg::MessageLifecycleState::Snoozed),
                    exclude_plain_chat: true,
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(browser_snoozed.items.len(), 1, "{engine:?}");
        assert_eq!(browser_snoozed.items[0].id, handoff_id, "{engine:?}");
        let browser_snoozed_paged = office
            .chat_inbox(
                &owner,
                org_proto::chat::ChatInboxParams {
                    state: Some(org_proto::msg::MessageLifecycleState::Snoozed),
                    exclude_plain_chat: true,
                    cursor: Some(1),
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert!(browser_snoozed_paged.items.is_empty(), "{engine:?}");
        assert_eq!(
            browser_snoozed.snoozed_snapshot, browser_snoozed_paged.snoozed_snapshot,
            "{engine:?}"
        );
        assert_ne!(
            agent_snoozed.snoozed_snapshot, browser_snoozed.snoozed_snapshot,
            "{engine:?}"
        );
    }
}

#[test]
fn non_approval_choice_and_yes_no_asks_expose_structured_options_inline_calls_and_explicit_recommendation(
) {
    for engine in [
        EngineChoice::Memory,
        EngineChoice::Sqlite(org_office_sqlite::sqlite_backend()),
    ] {
        let office = Arc::new(Office::for_test(TestOffice {
            engine: engine.clone(),
        }));
        let owner = office.owner_member_id().to_owned();
        let sender = hr(&office);
        let hq = crate::office_runtime::hq_inbox(Arc::clone(&office)).unwrap();

        // 1. Choice ask with default_value and NO explicit recommendation: never leaks raw default_option.
        let choice_no_rec_id = office
            .msg_ask(
                &sender,
                ChatAskParams {
                    id: uuid(),
                    to: "owner".into(),
                    body: Some("Pick a rollout strategy.".into()),
                    subject: Some("Rollout strategy".into()),
                    recommendation: None,
                    questions: vec![AskQuestion {
                        id: "strategy".into(),
                        question_type: AskQuestionType::Choice,
                        prompt: "Which rollout strategy?".into(),
                        options: vec![
                            AskOption {
                                id: "canary".into(),
                                label: "Canary".into(),
                                description: Some("Ship to 10% first".into()),
                            },
                            AskOption {
                                id: "all".into(),
                                label: "Full rollout".into(),
                                description: None,
                            },
                        ],
                        allow_multiple: false,
                        default_value: Some("canary".into()),
                        optional: false,
                    }],
                    required: false,
                    wait_ms: None,
                    hold_ms: None,
                    blocks: None,
                    approval: false,
                    addressed_to: None,
                    meta: Default::default(),
                    attachment_ids: Vec::new(),
                },
            )
            .unwrap()
            .unwrap()
            .result
            .ask_id;

        // 2. Choice ask WITH explicit human recommendation prose.
        let rec_ask_uuid = uuid();
        let rec_params = ChatAskParams {
            id: rec_ask_uuid.clone(),
            to: "owner".into(),
            body: None,
            subject: Some("DB engine".into()),
            recommendation: Some("  Prefer SQLite WAL for single-office simplicity.  ".into()),
            questions: vec![AskQuestion {
                id: "db".into(),
                question_type: AskQuestionType::Choice,
                prompt: "Which DB?".into(),
                options: vec![
                    AskOption {
                        id: "sqlite".into(),
                        label: "SQLite".into(),
                        description: Some("Embedded WAL".into()),
                    },
                    AskOption {
                        id: "pg".into(),
                        label: "Postgres".into(),
                        description: Some("External server".into()),
                    },
                ],
                allow_multiple: false,
                default_value: Some("sqlite".into()),
                optional: false,
            }],
            required: false,
            wait_ms: None,
            hold_ms: None,
            blocks: None,
            approval: false,
            addressed_to: None,
            meta: Default::default(),
            attachment_ids: Vec::new(),
        };
        let choice_rec_id = office
            .msg_ask(&sender, rec_params.clone())
            .unwrap()
            .unwrap()
            .result
            .ask_id;

        // Replay with altered recommendation is refused with AlreadyExists; >1024B refused with TooLarge.
        let mut altered_rec = rec_params.clone();
        altered_rec.recommendation = Some("Actually prefer Postgres.".into());
        let replay_err = office.msg_ask(&sender, altered_rec).unwrap().unwrap_err();
        assert_eq!(replay_err.code, org_proto::ErrorCode::AlreadyExists);

        let mut oversized_rec = rec_params;
        oversized_rec.id = uuid();
        oversized_rec.recommendation = Some("r".repeat(1025));
        let size_err = office.msg_ask(&sender, oversized_rec).unwrap().unwrap_err();
        assert_eq!(size_err.code, org_proto::ErrorCode::TooLarge);

        // 3. Single-question non-approval yes_no ask with default_value and whitespace-only
        //    recommendation: normalizes recommendation to None (and matches None on replay),
        //    emits inline Yes/No Calls and structured options.
        let yes_no_uuid = uuid();
        let yes_no_params = ChatAskParams {
            id: yes_no_uuid.clone(),
            to: "owner".into(),
            body: None,
            subject: Some("Nightly run".into()),
            recommendation: Some("   \t  ".into()),
            questions: vec![AskQuestion {
                id: "nightly".into(),
                question_type: AskQuestionType::YesNo,
                prompt: "Enable nightly run?".into(),
                options: Vec::new(),
                allow_multiple: false,
                default_value: Some("yes".into()),
                optional: false,
            }],
            required: false,
            wait_ms: None,
            hold_ms: None,
            blocks: None,
            approval: false,
            addressed_to: None,
            meta: Default::default(),
            attachment_ids: Vec::new(),
        };
        let yes_no_id = office
            .msg_ask(&sender, yes_no_params.clone())
            .unwrap()
            .unwrap()
            .result
            .ask_id;
        let mut yes_no_none_rec = yes_no_params;
        yes_no_none_rec.recommendation = None;
        let replayed_yes_no = office.msg_ask(&sender, yes_no_none_rec).unwrap().unwrap();
        assert_eq!(replayed_yes_no.result.ask_id, yes_no_id);

        // 3b. Approval yes_no ask with explicit recommendation keeps Approve/Deny, options: None.
        let approval_yn_id = office
            .msg_ask(
                &sender,
                ChatAskParams {
                    id: uuid(),
                    to: "owner".into(),
                    body: None,
                    subject: Some("Prod deploy approval".into()),
                    recommendation: Some("All gates passed; safe to approve.".into()),
                    questions: vec![AskQuestion {
                        id: "deploy".into(),
                        question_type: AskQuestionType::YesNo,
                        prompt: "Approve deploy?".into(),
                        options: Vec::new(),
                        allow_multiple: false,
                        default_value: Some("yes".into()),
                        optional: false,
                    }],
                    required: false,
                    wait_ms: None,
                    hold_ms: None,
                    blocks: None,
                    approval: true,
                    addressed_to: None,
                    meta: Default::default(),
                    attachment_ids: Vec::new(),
                },
            )
            .unwrap()
            .unwrap()
            .result
            .ask_id;

        // 4. Multi-select choice ask must NOT emit single-option inline Call actions.
        let multi_id = office
            .msg_ask(
                &sender,
                ChatAskParams {
                    id: uuid(),
                    to: "owner".into(),
                    body: None,
                    subject: Some("Channels".into()),
                    recommendation: None,
                    questions: vec![AskQuestion {
                        id: "ch".into(),
                        question_type: AskQuestionType::Choice,
                        prompt: "Which channels?".into(),
                        options: vec![
                            AskOption {
                                id: "a".into(),
                                label: "Alpha".into(),
                                description: None,
                            },
                            AskOption {
                                id: "b".into(),
                                label: "Beta".into(),
                                description: None,
                            },
                        ],
                        allow_multiple: true,
                        default_value: None,
                        optional: false,
                    }],
                    required: false,
                    wait_ms: None,
                    hold_ms: None,
                    blocks: None,
                    approval: false,
                    addressed_to: None,
                    meta: Default::default(),
                    attachment_ids: Vec::new(),
                },
            )
            .unwrap()
            .unwrap()
            .result
            .ask_id;

        let page = list(&hq, None, None);

        let choice_no_rec = page
            .items
            .iter()
            .find(|i| i.reference.ends_with(&choice_no_rec_id))
            .unwrap();
        assert_eq!(choice_no_rec.kind, InboxKind::Decision);
        assert_eq!(choice_no_rec.recommendation, None, "{engine:?}");
        assert_eq!(
            choice_no_rec.options.as_deref(),
            Some(
                &[
                    InboxOption {
                        id: "canary".into(),
                        label: "Canary".into(),
                        description: Some("Ship to 10% first".into()),
                        is_default: true,
                    },
                    InboxOption {
                        id: "all".into(),
                        label: "Full rollout".into(),
                        description: None,
                        is_default: false,
                    },
                ][..]
            )
        );
        let (op, params, input) = call_action(choice_no_rec, "Canary");
        assert_eq!(op, "chat.answer");
        assert_eq!(params["ask_id"].as_str(), Some(choice_no_rec_id.as_str()));
        assert_eq!(params["option_id"].as_str(), Some("canary"));
        let input = input.unwrap();
        assert!(!input.required && takes_files(input));
        let answer_choice: ChatAnswerParams = filled(params, json!({"text": "Start with EU"}));
        let committed = office.chat_answer(&owner, answer_choice).unwrap().unwrap();
        assert_eq!(committed.result.answer.option_id.as_deref(), Some("canary"));
        assert_eq!(
            committed.result.answer.text.as_deref(),
            Some("Start with EU")
        );

        let choice_rec = page
            .items
            .iter()
            .find(|i| i.reference.ends_with(&choice_rec_id))
            .unwrap();
        assert_eq!(
            choice_rec.recommendation.as_deref(),
            Some("Prefer SQLite WAL for single-office simplicity.")
        );

        let yes_no = page
            .items
            .iter()
            .find(|i| i.reference.ends_with(&yes_no_id))
            .unwrap();
        assert_eq!(yes_no.kind, InboxKind::Question);
        assert_eq!(yes_no.recommendation, None);
        assert_eq!(
            yes_no.options.as_deref(),
            Some(
                &[
                    InboxOption {
                        id: "yes".into(),
                        label: "Yes".into(),
                        description: None,
                        is_default: true,
                    },
                    InboxOption {
                        id: "no".into(),
                        label: "No".into(),
                        description: None,
                        is_default: false,
                    },
                ][..]
            )
        );
        let (op, params, input) = call_action(yes_no, "Yes");
        assert_eq!(op, "chat.answer");
        assert_eq!(params["option_id"].as_str(), Some("yes"));
        assert!(input.is_none());
        let (no_op, no_params, no_input) = call_action(yes_no, "No");
        assert_eq!(no_op, "chat.answer");
        assert_eq!(no_params["option_id"].as_str(), Some("no"));
        assert!(no_input.is_none());
        let answer_yn: ChatAnswerParams = filled(params, json!({}));
        office.chat_answer(&owner, answer_yn).unwrap().unwrap();

        let multi = page
            .items
            .iter()
            .find(|i| i.reference.ends_with(&multi_id))
            .unwrap();
        assert_eq!(multi.options, None);
        assert!(multi
            .actions
            .iter()
            .all(|a| !matches!(a, Action::Call { .. })));

        let approval_yn = page
            .items
            .iter()
            .find(|i| i.reference.ends_with(&approval_yn_id))
            .unwrap();
        assert_eq!(approval_yn.kind, InboxKind::Approval);
        assert_eq!(approval_yn.options, None);
        assert_eq!(
            approval_yn.recommendation.as_deref(),
            Some("All gates passed; safe to approve.")
        );
        assert_eq!(call_action(approval_yn, "Approve").1["option_id"], "yes");
        assert_eq!(call_action(approval_yn, "Deny").1["option_id"], "no");

        // Past reply cutoff clears inline choice Calls, leaving only Open.
        let choice_entry = office
            .open_owner_inbox_entries(100)
            .unwrap()
            .into_iter()
            .find(|e| e.header.id == choice_rec_id)
            .unwrap();
        let cutoff = choice_entry
            .card
            .as_ref()
            .unwrap()
            .inbox_cutoff_ms(&choice_entry.header.created_at)
            .unwrap();
        let expired_choice = build_inbox_item(&office.info().office_id, choice_entry, cutoff);
        assert!(expired_choice.dismissable);
        assert!(expired_choice
            .actions
            .iter()
            .all(|a| !matches!(a, Action::Call { .. })));

        let after = list(&hq, None, None);
        for answered in [&choice_no_rec_id, &yes_no_id] {
            assert!(!after
                .items
                .iter()
                .any(|i| i.reference.ends_with(answered.as_str())));
        }
    }
}
