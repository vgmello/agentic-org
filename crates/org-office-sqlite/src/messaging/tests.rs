//! TASK-285 query plans, statement counts and latency against the protected SQLite adapter.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use org_office::messaging::ports::{
    ChannelWatchQuery, ConversationMessageFilter, InboxQuery, MailboxHeaderQuery, MessagePosition,
    SnoozeWakeQuery,
};
use org_office::testkit_support::store_open::{ListConversationsRead, ReadOp};
use org_proto::{
    attachments::AttachmentFilter, chat::ChatConversationsParams, msg::MessageLifecycleState,
};
use org_store::{testkit::engine_suite::cursor, Engine, Id};
use rusqlite::{params, params_from_iter, trace::TraceEventCodes, Connection, StatementStatus};

use super::{activity, create_messaging_schema, history, inbox, mailbox, snoozed, unread, watcher};

const ORG: &str = "01900000-0000-7000-8000-000000000001";
const OFFICE: &str = "01900000-0000-7000-8000-000000000002";
const SENDER: &str = "01900000-0000-7000-8000-000000000003";
const VIEWER: &str = "01900000-0000-7000-8000-000000000004";
const NOW: &str = "2026-11-29T00:00:00Z";

fn conversation_ids() -> Vec<Id> {
    (100..120)
        .map(|n| Id::parse(&format!("01900000-0000-7000-8000-{n:012x}")).unwrap())
        .collect()
}

#[test]
fn automatic_channel_summaries_use_a_fixed_number_of_statements() {
    const OWNER_TEAM: &str = "01900000-0000-7000-8000-000000000005";
    const CONTRIBUTOR_TEAM: &str = "01900000-0000-7000-8000-000000000006";
    const REPO: &str = "01900000-0000-7000-8000-000000000007";
    let owner = Id::parse(VIEWER).unwrap();
    let viewer = Id::parse(SENDER).unwrap();
    let mut costs = Vec::new();
    for count in [4, 64] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap().join("office.db");
        let engine = crate::SqliteEngine::open(&path)
            .unwrap()
            .for_organization(&Id::parse(ORG).unwrap());
        let tx = engine.begin().unwrap();
        tx.db().execute_batch(&format!(
            "INSERT INTO organizations (id, slug, schema_version, revision, name,
                 organization_repository_id, state_branch)
             VALUES ('{ORG}', 'org', 1, 1, 'Org', '{REPO}', 'org/state');
             INSERT INTO repositories (organization_id, id, schema_version, revision, kind, remote_url)
             VALUES ('{ORG}', '{REPO}', 1, 1, 'remote', 'https://example.test/seed.git');
             INSERT INTO teams (organization_id, id, number, schema_version, revision, name, slug)
             VALUES ('{ORG}', '{OWNER_TEAM}', 1, 1, 1, 'Owning', 'owning'),
                    ('{ORG}', '{CONTRIBUTOR_TEAM}', 2, 1, 1, 'Contributing', 'contributing');
             INSERT INTO employees (organization_id, id, handle, schema_version, revision, kind,
                 name, status, home_team_id)
             VALUES ('{ORG}', '{VIEWER}', 'owner', 1, 1, 'person',
                         'Owner', 'active', '{OWNER_TEAM}'),
                    ('{ORG}', '{SENDER}', 'contributor', 1, 1, 'agent',
                         'Contributor', 'active', '{CONTRIBUTOR_TEAM}');
             WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<{count})
             INSERT INTO projects (organization_id, id, number, schema_version, revision, slug,
                 name, owner_team_id)
             SELECT '{ORG}', printf('01900000-0000-7000-8000-%012x', n+100), n, 1, 1,
                 'project-'||n, 'Project '||n, '{OWNER_TEAM}' FROM numbers;
             INSERT INTO project_contributing_teams (organization_id, project_id, team_id)
             SELECT organization_id, id, '{CONTRIBUTOR_TEAM}' FROM projects WHERE number%2=1;
             INSERT INTO project_repositories (organization_id, project_id, repository_id, integration_branch)
             SELECT organization_id, id, '{REPO}', 'main' FROM projects;"
        )).unwrap();
        engine.commit(tx, &cursor(1)).unwrap();

        let mut snapshot = engine.snapshot().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        for connection in [&mut snapshot.db, &mut snapshot.msg_db] {
            let counter = Arc::clone(&calls);
            connection
                .as_mut()
                .unwrap()
                .trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |_: rusqlite::trace::TraceEvent<'_>| {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }),
                )
                .unwrap();
        }
        let answer = ListConversationsRead {
            viewer: viewer.clone(),
            owner: owner.clone(),
            params: ChatConversationsParams::default(),
            now_utc: NOW.to_owned(),
        }
        .read(&snapshot)
        .unwrap();
        let statement_count = calls.load(Ordering::Relaxed);
        costs.push(statement_count);
        eprintln!("{count} project channels: {statement_count} SQL statements");
        assert_eq!(answer.conversations.len(), count + 3);
        for (name, viewer_included) in [("project-1", true), ("project-2", false)] {
            let channel = answer
                .conversations
                .iter()
                .find(|row| row.name.as_deref() == Some(name))
                .unwrap();
            assert_eq!(channel.is_member, viewer_included);
            assert!(channel
                .members
                .iter()
                .any(|row| row.employee_id == owner.as_str()));
            assert_eq!(
                channel
                    .members
                    .iter()
                    .any(|row| row.employee_id == viewer.as_str()),
                viewer_included
            );
        }
    }
    assert!(costs[0] > 0);
    assert_eq!(costs[0], costs[1], "{costs:?}");
}

fn fixture(size: i64) -> (Connection, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("protected.sqlite");
    let mut db = super::connect_writer(&path).unwrap();
    create_messaging_schema(&db).unwrap();
    let transaction = db.transaction().unwrap();
    transaction
        .execute("INSERT INTO messaging_organizations VALUES (?1)", [ORG])
        .unwrap();
    transaction
        .execute(
            "INSERT INTO messaging_offices VALUES (?1, ?2)",
            [ORG, OFFICE],
        )
        .unwrap();
    for employee in [SENDER, VIEWER] {
        transaction
            .execute(
                "INSERT INTO messaging_employees VALUES (?1, ?2)",
                [ORG, employee],
            )
            .unwrap();
    }
    for conv in conversation_ids() {
        transaction.execute(
            "INSERT INTO conversations (organization_id, id, kind, created_at) VALUES (?1, ?2, 'channel', ?3)",
            params![ORG, conv.as_str(), NOW],
        ).unwrap();
        for member in [VIEWER, SENDER] {
            transaction.execute(
                "INSERT INTO conversation_memberships (organization_id, conversation_id, employee_id, joined_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![ORG, conv.as_str(), member, NOW],
            ).unwrap();
        }
    }
    transaction.execute(
        "WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM numbers WHERE n < ?4)
         INSERT INTO messages
           (organization_id,id,conversation_id,sender_kind,sender_employee_id,sender_display_name,
            kind,body_markdown,created_at,origin_office_id,origin_incarnation,origin_sequence,
            org_epoch,org_sequence,content_sha256)
         SELECT ?1, printf('01900000-0000-7000-8000-%012x', n + 1000),
           printf('01900000-0000-7000-8000-%012x', 100 + n % 20),
           'employee', ?2, 'Sender', 'msg', 'Test message',
           strftime('%Y-%m-%dT%H:%M:%fZ', 1795900000 + n, 'unixepoch'),
           ?3, 'bench', n, 1, 1, printf('%064d',0)
         FROM numbers",
        params![ORG, SENDER, OFFICE, size],
    ).unwrap();
    transaction
        .execute(
            "INSERT INTO messaging_local_meta (organization_id,message_id,local_seq)
         SELECT organization_id,id,origin_sequence FROM messages WHERE organization_id = ?1",
            [ORG],
        )
        .unwrap();
    transaction
        .execute(
            "INSERT INTO message_recipient_states
           (organization_id,message_id,conversation_id,employee_id,state,updated_at,
            owner_office_id,origin_incarnation,origin_sequence,org_epoch,org_sequence)
         SELECT organization_id,id,conversation_id,?2,
           CASE WHEN origin_sequence > ?5 - 40 THEN 'unread'
                WHEN origin_sequence % 2 = 0 THEN 'read' ELSE 'done' END,
           ?3,?4,'bench',origin_sequence,1,1 FROM messages WHERE organization_id = ?1",
            params![ORG, VIEWER, NOW, OFFICE, size],
        )
        .unwrap();
    transaction.commit().unwrap();
    db.execute_batch("ANALYZE;").unwrap();
    (db, folder)
}

fn unread_page() -> InboxQuery<'static> {
    InboxQuery {
        state: Some(MessageLifecycleState::Unread),
        because: None,
        sender: None,
        thread_id: None,
        attachments: Default::default(),
        cursor: None,
        limit: 20,
        exclude_plain_chat: false,
    }
}

#[test]
fn default_ask_projection_is_bounded_and_office_scoped() {
    let (db, _dir) = fixture(140);
    let foreign = "01900000-0000-7000-8000-000000000009";
    db.execute(
        "INSERT INTO messaging_offices VALUES (?1, ?2)",
        [ORG, foreign],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET kind = 'request', metadata_json = json_object('card', json_object('default_at', ?1, 'questions', json_array(json_object('default_value', 'yes'))))",
        [NOW],
    ).unwrap();
    db.execute(
        "UPDATE messages SET origin_office_id = ?1 WHERE origin_sequence = 1",
        [foreign],
    )
    .unwrap();
    let query = "SELECT message_id FROM messaging_default_asks
                 WHERE organization_id = ?1 AND origin_office_id = ?2 AND default_at <= ?3
                 ORDER BY default_at, message_id LIMIT 128";
    let ids = db
        .prepare(query)
        .unwrap()
        .query_map(params![ORG, OFFICE, NOW], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(ids.len(), 128);
    let foreign_id: String = db
        .query_row(query, params![ORG, foreign, NOW], |r| r.get(0))
        .unwrap();
    assert!(!ids.contains(&foreign_id));
    db.execute(
        "INSERT INTO messaging_answers (organization_id,conversation_id,message_id,employee_id,revision,answer_json)
         SELECT organization_id,conversation_id,id,?1,1,'{}' FROM messages WHERE id = ?2",
        params![VIEWER, ids[0]],
    ).unwrap();
    let first_exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM messaging_default_asks WHERE organization_id=?1 AND message_id=?2)", params![ORG, ids[0]], |r| r.get(0)).unwrap();
    assert!(!first_exists);
}

#[test]
fn history_uses_the_conversation_index_without_a_sort() {
    let (db, _dir) = fixture(10_000);
    let conv = conversation_ids().remove(0);
    let anchor = MessagePosition {
        created_at: "2026-11-28T00:00:00Z".to_owned(),
        local_seq: 200,
        id: "anchor".to_owned(),
    };
    for (filter, newest, index) in [
        (
            ConversationMessageFilter::default(),
            true,
            "messaging_history_by_conversation",
        ),
        (
            ConversationMessageFilter {
                before_sequence: Some(480),
                ..Default::default()
            },
            true,
            "messaging_history_by_conversation",
        ),
        (
            ConversationMessageFilter {
                after_position: Some(&anchor),
                ..Default::default()
            },
            false,
            "messaging_history_by_conversation",
        ),
        (
            ConversationMessageFilter {
                thread_id: Some("sparse-thread"),
                ..Default::default()
            },
            false,
            "messaging_history_by_thread",
        ),
    ] {
        let (sql, args) = history::page_statement(ORG, &conv, filter, newest, 20).unwrap();
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let lines: Vec<String> = stmt
            .query_map(params_from_iter(args), |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(lines.iter().any(|line| line.contains(index)), "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|line| !line.contains("USE TEMP B-TREE") && !line.starts_with("SCAN ")),
            "{lines:?}"
        );
    }
}

#[test]
fn watcher_retains_each_origin_prefix_when_context_and_open_asks_are_skipped() {
    let (db, _dir) = fixture(400);
    let conv = conversation_ids().remove(0);
    db.execute(
        "UPDATE messages SET origin_incarnation = 'changed'
           WHERE organization_id = ?1 AND conversation_id = ?2 AND origin_sequence % 40 = 0",
        params![ORG, conv.as_str()],
    )
    .unwrap();
    let origins = watcher::origins(&db, ORG, &conv).unwrap();
    let heads: Vec<_> = origins
        .iter()
        .map(|head| {
            (
                head.office_id.as_str(),
                head.incarnation.as_str(),
                head.sequence,
            )
        })
        .collect();
    assert_eq!(heads, [(OFFICE, "bench", 380), (OFFICE, "changed", 400)]);
    let question: String = db
        .query_row(
            "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = 100",
            [ORG],
            |row| row.get(0),
        )
        .unwrap();
    let watermarks = [
        (format!("{OFFICE}:bench"), 95),
        (format!("{OFFICE}:changed"), 80),
    ]
    .into();
    let messages = watcher::candidates(
        &db,
        ORG,
        &conv,
        ChannelWatchQuery {
            watermarks: &watermarks,
            open_questions: &[&question],
            context_limit: 2,
            per_origin_limit: 2,
            pending_limit: None,
        },
    )
    .unwrap();
    let positions: Vec<_> = messages.iter().map(|msg| msg.origin_sequence).collect();
    assert_eq!(positions, [80, 60, 140, 180, 120, 160]);
    db.execute(
        "UPDATE messages SET created_at = '2026-12-01T00:00:00Z'
         WHERE organization_id = ?1 AND origin_sequence = 20",
        [ORG],
    )
    .unwrap();
    let messages = watcher::candidates(
        &db,
        ORG,
        &conv,
        ChannelWatchQuery {
            watermarks: &watermarks,
            open_questions: &[&question],
            context_limit: 2,
            per_origin_limit: 2,
            pending_limit: None,
        },
    )
    .unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|msg| msg.origin_sequence)
            .collect::<Vec<_>>(),
        [20, 80, 140, 180, 120, 160]
    );
    db.execute(
        "UPDATE messages SET created_at = '2024-01-01T00:00:00Z'
          WHERE organization_id = ?1 AND origin_sequence = 180",
        [ORG],
    )
    .unwrap();
    let bounded = watcher::candidates(
        &db,
        ORG,
        &conv,
        ChannelWatchQuery {
            watermarks: &watermarks,
            open_questions: &[&question],
            context_limit: 0,
            per_origin_limit: 2,
            pending_limit: Some(2),
        },
    )
    .unwrap();
    assert!(bounded
        .iter()
        .map(|message| message.origin_sequence)
        .eq([140, 120]));
}

#[test]
fn mailbox_reply_chooses_the_first_visible_recipient_and_preserves_wire_order() {
    let (db, _dir) = fixture(100);
    let message_id = |sequence| -> String {
        db.query_row(
            "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = ?2",
            params![ORG, sequence],
            |row| row.get(0),
        )
        .unwrap()
    };
    let ask = message_id(20);
    db.execute(
        "UPDATE messages SET sender_employee_id = ?3 WHERE organization_id = ?1 AND id = ?2",
        params![ORG, &ask, VIEWER],
    )
    .unwrap();
    let earlier = message_id(40);
    let reply = message_id(60);
    db.execute(
        "UPDATE messages SET reply_to_message_id = ?2
           WHERE organization_id = ?1 AND id IN (?3, ?4)",
        params![ORG, &ask, &earlier, &reply],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message_recipient_states
           (organization_id,message_id,conversation_id,employee_id,state,updated_at,
            owner_office_id,origin_incarnation,origin_sequence,org_epoch,org_sequence)
         SELECT organization_id,message_id,conversation_id,?3,state,updated_at,
                owner_office_id,origin_incarnation,origin_sequence + 100,org_epoch,org_sequence
           FROM message_recipient_states WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, &earlier, SENDER],
    )
    .unwrap();
    let first = mailbox::message(&db, ORG, &earlier).unwrap().unwrap();
    assert_eq!(first.first_recipient.unwrap().employee_id.as_str(), SENDER);
    let found = mailbox::reply_for_ask(&db, ORG, &ask, SENDER)
        .unwrap()
        .unwrap();
    assert_eq!(found.message.id, reply);
    assert_eq!(found.local_seq, 60);
}

#[test]
fn owner_page_keeps_read_asks_until_the_selected_outcome_closes_them() {
    let (db, _dir) = fixture(100);
    db.execute(
        "UPDATE messages SET kind = 'handoff' WHERE organization_id = ?1",
        [ORG],
    )
    .unwrap();
    let owner = Id::parse(VIEWER).unwrap();
    let ask_id: String = db
        .query_row(
            "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = 60",
            [ORG],
            |row| row.get(0),
        )
        .unwrap();
    let card = r#"{"card":{"questions":[],"wait_ms":60000,"wait_until":"2026-12-01T00:00:00Z"}}"#;
    db.execute(
        "UPDATE messages SET kind = 'request', metadata_json = ?2
         WHERE organization_id = ?1 AND origin_sequence IN (58, 60)",
        params![ORG, card],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET kind = 'request', metadata_json = ?2
         WHERE organization_id = ?1 AND origin_sequence = 56",
        params![ORG, r#"{"card":{}}"#],
    )
    .unwrap();
    inbox::classify_read_requests(&db).unwrap();
    let read_choices = |limit| {
        inbox::owner_page(&db, ORG, &owner, limit)
            .unwrap()
            .into_iter()
            .filter(|row| row.delivery.state == MessageLifecycleState::Read)
            .map(|row| row.local_seq)
            .collect::<Vec<_>>()
    };
    // Forty unread deliveries precede the asks. A 41-row page uses the recent
    // prefix, and a 100-row page uses the exact fallback.
    assert_eq!(read_choices(41), [60]);
    assert_eq!(read_choices(100), [60, 58]);
    let withdrawal = serde_json::json!({
        "kind": "withdrawal",
        "record": { "by": VIEWER, "at": NOW }
    });
    db.execute(
        "INSERT INTO messaging_answers
           (organization_id,conversation_id,message_id,employee_id,revision,reason,answer_json)
         SELECT organization_id,conversation_id,id,?3,1,NULL,'{}'
           FROM messages WHERE organization_id = ?1 AND id = ?2
         UNION ALL
         SELECT organization_id,conversation_id,id,?4,1,'origin-close',?5
           FROM messages WHERE organization_id = ?1 AND id = ?2",
        params![ORG, ask_id, SENDER, VIEWER, withdrawal.to_string()],
    )
    .unwrap();
    assert_eq!(read_choices(41), [58]);
    assert_eq!(read_choices(100), [58]);
    inbox::classify_read_requests(&db).unwrap();
    let closed: i64 = db.query_row(
        "SELECT is_open FROM messaging_read_request_deliveries WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, ask_id],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(closed, 0);
    assert_eq!(read_choices(41), [58]);
}

#[test]
fn inbox_pages_use_a_bounded_prefix_when_the_page_is_full() {
    let owner = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET kind = 'handoff' WHERE organization_id = ?1",
            [ORG],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread'
             WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let page = inbox::owner_page(&db, ORG, &owner, 20).unwrap();
        let size = u64::try_from(size).unwrap();
        assert_eq!(
            page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
            (size - 19..=size).rev().collect::<Vec<_>>()
        );
        let owner_cost = steps.swap(0, Ordering::Relaxed);
        let cursor = size - 100;
        let page = inbox::page(
            &db,
            ORG,
            &owner,
            InboxQuery {
                sender: Some(&sender),
                cursor: Some(cursor),
                attachments: AttachmentFilter {
                    has_image: Some(false),
                    has_file: None,
                },
                ..unread_page()
            },
        )
        .unwrap();
        assert_eq!(
            page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
            (cursor - 20..cursor).rev().collect::<Vec<_>>()
        );
        costs.push([owner_cost, steps.load(Ordering::Relaxed)]);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn inbox_thread_pages_seek_the_thread_and_keep_the_recipient_filter() {
    let viewer = Id::parse(VIEWER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        let root: String = db
            .query_row(
                "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = 12",
                [ORG],
                |row| row.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE messages SET thread_root_id = ?2 WHERE organization_id = ?1
               AND origin_sequence >= 32 AND origin_sequence % 20 = 12",
            params![ORG, root],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq WHERE organization_id = ?1
               AND local_seq >= 32 AND local_seq % 20 = 12",
            [ORG],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states
                SET employee_id = CASE WHEN origin_sequence >= 92 AND origin_sequence % 20 = 12
                                       THEN ?3 ELSE employee_id END,
                    state = CASE WHEN origin_sequence = 52 THEN 'read' ELSE 'unread' END
              WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER, SENDER],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let query = InboxQuery {
            thread_id: Some(&root),
            limit: 2,
            ..unread_page()
        };
        let first = inbox::page(&db, ORG, &viewer, query).unwrap();
        assert_eq!(
            first.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
            [72, 32]
        );
        let second = inbox::page(
            &db,
            ORG,
            &viewer,
            InboxQuery {
                cursor: Some(first[1].local_seq),
                ..query
            },
        )
        .unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].message.id, root);
        let other_recipient_cost = steps.load(Ordering::Relaxed);
        db.execute(
            "UPDATE message_recipient_states SET employee_id = ?2, state = 'done'
              WHERE organization_id = ?1 AND employee_id = ?3
                AND origin_sequence >= 92 AND origin_sequence % 20 = 12",
            params![ORG, VIEWER, SENDER],
        )
        .unwrap();
        let sequences = |query| {
            inbox::page(&db, ORG, &viewer, query)
                .unwrap()
                .into_iter()
                .map(|row| row.local_seq)
                .collect::<Vec<_>>()
        };
        steps.store(0, Ordering::Relaxed);
        assert_eq!(sequences(query), [72, 32]);
        let completed_cost = steps.load(Ordering::Relaxed);

        db.execute(
            "UPDATE message_recipient_states SET state = 'unread',
               delivered_because = CASE WHEN origin_sequence = 32 THEN 'mention' ELSE 'thread_reply' END
              WHERE organization_id = ?1 AND employee_id = ?2
                AND origin_sequence >= 32 AND origin_sequence % 20 = 12",
            params![ORG, VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET sender_employee_id = ?2 WHERE organization_id = ?1 AND origin_sequence = 32",
            params![ORG, VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq WHERE organization_id = ?1 AND local_seq = 32",
            [ORG],
        )
        .unwrap();
        db.execute(
            "INSERT INTO message_attachments
               (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
             SELECT organization_id, id, 'image', 'test-image', 'image/png', 12, printf('%064d', 0)
               FROM messages WHERE organization_id = ?1 AND origin_sequence = 32",
            [ORG],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        for shape in [
            InboxQuery {
                sender: Some(&viewer),
                ..query
            },
            InboxQuery {
                because: Some(org_proto::chat::DeliveredBecause::Mention),
                ..query
            },
            InboxQuery {
                attachments: AttachmentFilter {
                    has_image: Some(true),
                    has_file: None,
                },
                ..query
            },
        ] {
            assert_eq!(sequences(shape), [32]);
        }
        costs.push([
            other_recipient_cost,
            completed_cost,
            steps.load(Ordering::Relaxed),
        ]);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn inbox_pages_include_older_deliveries_when_the_prefix_is_sparse() {
    let (db, _dir) = fixture(400);
    db.execute(
        "UPDATE messages SET kind = 'handoff' WHERE organization_id = ?1",
        [ORG],
    )
    .unwrap();
    let owner = Id::parse(VIEWER).unwrap();
    db.execute(
        "UPDATE message_recipient_states SET state = CASE origin_sequence
              WHEN 12 THEN 'unread' WHEN 13 THEN 'unread' ELSE 'done' END
         WHERE organization_id = ?1 AND employee_id = ?2",
        params![ORG, VIEWER],
    )
    .unwrap();
    let body = "Older delivery details. ".repeat(600);
    db.execute(
        "UPDATE messages SET body_markdown = ?2
          WHERE organization_id = ?1 AND origin_sequence = 13",
        params![ORG, body],
    )
    .unwrap();
    let owner_page = inbox::owner_page(&db, ORG, &owner, 2).unwrap();
    let chat_page = inbox::page(
        &db,
        ORG,
        &owner,
        InboxQuery {
            limit: 2,
            ..unread_page()
        },
    )
    .unwrap();
    for page in [owner_page, chat_page] {
        assert_eq!(
            page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
            [13, 12]
        );
        assert_eq!(page[0].message.body_markdown, body);
    }
}

#[test]
fn sparse_inbox_sender_and_attachment_pages_seek_scoped_deliveries() {
    let viewer = Id::parse(VIEWER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread',
               delivered_because = CASE WHEN origin_sequence = 60 THEN 'mention' ELSE delivered_because END,
               employee_id = CASE WHEN origin_sequence = 40 THEN ?3 ELSE employee_id END
              WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER, SENDER],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET sender_employee_id = ?2
              WHERE organization_id = ?1 AND origin_sequence IN (20, 40)",
            params![ORG, VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = ?1 AND local_seq IN (20, 40)",
            [ORG],
        )
        .unwrap();
        db.execute(
            "INSERT INTO message_attachments
               (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
             SELECT organization_id, id, 'image', 'test-image', 'image/png', 12, printf('%064d', 0)
               FROM messages WHERE organization_id = ?1 AND origin_sequence IN (20, 40, 60)",
            [ORG],
        )
        .unwrap();
        let attachment = AttachmentFilter {
            has_image: Some(true),
            has_file: None,
        };
        let base = InboxQuery {
            limit: 3,
            state: None,
            ..unread_page()
        };
        let sender = InboxQuery {
            sender: Some(&viewer),
            ..base
        };
        let combined = InboxQuery {
            attachments: attachment,
            ..sender
        };
        let steps = profile_steps(&mut db);
        let mut size_costs = Vec::new();
        for (query, expected) in [
            (sender, &[20][..]),
            (
                InboxQuery {
                    attachments: attachment,
                    ..base
                },
                &[60, 20],
            ),
            (combined, &[20]),
            (
                InboxQuery {
                    cursor: Some(20),
                    ..combined
                },
                &[],
            ),
        ] {
            steps.store(0, Ordering::Relaxed);
            let page = inbox::page(&db, ORG, &viewer, query).unwrap();
            assert_eq!(
                page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
                expected
            );
            size_costs.push(steps.load(Ordering::Relaxed));
        }
        costs.push(size_costs);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn sparse_owner_inbox_preserves_ask_eligibility_and_wire_order() {
    let (mut db, _dir) = fixture(10_000);
    db.execute(
        "UPDATE messages SET kind = 'handoff' WHERE organization_id = ?1",
        [ORG],
    )
    .unwrap();
    let owner = Id::parse(VIEWER).unwrap();
    db.execute(
        "UPDATE message_recipient_states SET
            employee_id = CASE WHEN origin_sequence > 9700 THEN ?3 ELSE employee_id END,
            state = CASE WHEN origin_sequence IN (13, 9693, 9698, 9699) THEN 'read' ELSE 'unread' END
         WHERE organization_id = ?1 AND employee_id = ?2",
        params![ORG, VIEWER, SENDER],
    )
    .unwrap();
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 9700
         WHERE organization_id = ?1 AND local_seq = 13",
        [ORG],
    )
    .unwrap();
    let card = r#"{"card":{"questions":[],"wait_ms":60000,"wait_until":"2026-12-01T00:00:00Z"}}"#;
    db.execute(
        "UPDATE messages SET metadata_json = ?2,
            kind = CASE WHEN origin_sequence = 9696 THEN 'msg' ELSE 'request' END
         WHERE organization_id = ?1 AND origin_sequence IN (13, 9695, 9696, 9699)",
        params![ORG, card],
    )
    .unwrap();
    let withdrawal = serde_json::json!({
        "kind": "withdrawal",
        "record": { "by": VIEWER, "at": NOW }
    });
    db.execute(
        "INSERT INTO messaging_answers
           (organization_id,conversation_id,message_id,employee_id,revision,reason,answer_json)
         SELECT organization_id,conversation_id,id,?2,1,'origin-close',?3
           FROM messages WHERE organization_id = ?1 AND origin_sequence IN (9695, 9699)",
        params![ORG, VIEWER, withdrawal.to_string()],
    )
    .unwrap();
    inbox::classify_read_requests(&db).unwrap();
    db.execute(
        "UPDATE messages SET kind = 'request', metadata_json = ?2
         WHERE organization_id = ?1 AND origin_sequence = 9698",
        params![ORG, card],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET kind = 'request', metadata_json = ?2
         WHERE organization_id = ?1 AND origin_sequence = 9693",
        params![ORG, r#"{"card":{}}"#],
    )
    .unwrap();

    // The newest 300 deliveries belong to the other recipient, forcing the fallback.
    let steps = profile_steps(&mut db);
    let page = inbox::owner_page(&db, ORG, &owner, 6).unwrap();
    assert_eq!(
        page.iter()
            .map(|row| (
                row.local_seq,
                row.message.origin_sequence,
                row.delivery.state
            ))
            .collect::<Vec<_>>(),
        [
            (9700, 9700, MessageLifecycleState::Unread),
            (9700, 13, MessageLifecycleState::Read),
            (9698, 9698, MessageLifecycleState::Read),
            (9697, 9697, MessageLifecycleState::Unread),
            (9694, 9694, MessageLifecycleState::Unread),
            (9692, 9692, MessageLifecycleState::Unread),
        ]
    );
    assert!(page.iter().all(|row| row.delivery.employee_id == owner));
    let steps = steps.load(Ordering::Relaxed);
    assert!(
        (1..=12_000).contains(&steps),
        "sparse owner inbox VM steps: {steps}"
    );
}

#[test]
fn sparse_inbox_uses_wire_order_for_delivery_only_filters() {
    let (mut db, _dir) = fixture(10_000);
    let viewer = Id::parse(VIEWER).unwrap();
    db.execute(
        "UPDATE message_recipient_states SET
            employee_id = CASE WHEN origin_sequence > 9700 THEN ?3 ELSE employee_id END,
            state = 'unread',
            delivered_because = CASE WHEN origin_sequence IN (13, 9697, 9698, 9700)
                                     THEN 'mention' ELSE 'addressed' END
         WHERE organization_id = ?1 AND employee_id = ?2",
        params![ORG, VIEWER, SENDER],
    )
    .unwrap();
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 9700
         WHERE organization_id = ?1 AND local_seq = 13",
        [ORG],
    )
    .unwrap();
    let body = "Old remote delivery, received after other messages.";
    db.execute(
        "UPDATE messages SET body_markdown = ?2 WHERE organization_id = ?1 AND origin_sequence = 13",
        params![ORG, body],
    )
    .unwrap();

    let steps = profile_steps(&mut db);
    let query = InboxQuery {
        because: Some(org_proto::chat::DeliveredBecause::Mention),
        limit: 2,
        ..unread_page()
    };
    let page = inbox::page(&db, ORG, &viewer, query).unwrap();
    assert_eq!(
        page.iter()
            .map(|row| (row.local_seq, row.message.origin_sequence))
            .collect::<Vec<_>>(),
        [(9700, 9700), (9700, 13)]
    );
    assert_eq!(page[1].message.body_markdown, body);
    let next = inbox::page(
        &db,
        ORG,
        &viewer,
        InboxQuery {
            cursor: Some(page[1].local_seq),
            ..query
        },
    )
    .unwrap();
    assert_eq!(
        next.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
        [9698, 9697]
    );
    let steps = steps.load(Ordering::Relaxed);
    assert!(
        (1..=12_000).contains(&steps),
        "sparse inbox VM steps: {steps}"
    );
}

#[test]
fn replacing_delivery_states_reuses_ask_classifications() {
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        let card =
            r#"{"card":{"questions":[],"wait_ms":60000,"wait_until":"2026-12-01T00:00:00Z"}}"#;
        db.execute(
            "UPDATE messages SET kind = 'request', metadata_json = ?2
             WHERE organization_id = ?1 AND origin_sequence % 20 = 0",
            params![ORG, card],
        )
        .unwrap();
        inbox::classify_read_requests(&db).unwrap();
        let conv = conversation_ids().remove(0);
        db.execute(
            "CREATE TEMP TABLE snapshot AS SELECT * FROM message_recipient_states
             WHERE organization_id = ?1 AND conversation_id = ?2 AND employee_id = ?3",
            params![ORG, conv.as_str(), VIEWER],
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        tx.execute(
            "DELETE FROM message_recipient_states WHERE organization_id = ?1
             AND conversation_id = ?2 AND employee_id = ?3",
            params![ORG, conv.as_str(), VIEWER],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO message_recipient_states SELECT * FROM snapshot",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
        let pending = |db: &Connection| {
            db.query_row(
                "SELECT count(*) FROM messaging_read_request_deliveries WHERE is_open IS NULL",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!(pending(&db), 0);
        db.execute(
            "UPDATE messages SET metadata_json = ?2 WHERE organization_id = ?1 AND origin_sequence = 20",
            params![ORG, r#"{"card":{}}"#],
        )
        .unwrap();
        assert_eq!(pending(&db), 1);
        let steps = profile_steps(&mut db);
        inbox::classify_read_requests(&db).unwrap();
        costs.push(steps.load(Ordering::Relaxed));
        assert_eq!(pending(&db), 0);
    }
    assert!(costs[1] < costs[0] + 100, "{costs:?}");
}

#[test]
fn invalid_snooze_deadline_preserves_the_saved_page_offset() {
    let (db, _dir) = fixture(100);
    db.execute(
        "UPDATE message_recipient_states SET state = 'snoozed',
           snoozed_until = CASE origin_sequence
              WHEN 80 THEN '2026-12-02T00:00:00Z'
              WHEN 90 THEN 'imported-invalid'
              ELSE '2026-12-01T00:00:00Z' END
         WHERE organization_id = ?1 AND origin_sequence IN (80, 90, 100)",
        [ORG],
    )
    .unwrap();
    let query = InboxQuery {
        state: Some(MessageLifecycleState::Snoozed),
        limit: 2,
        cursor: Some(1),
        ..unread_page()
    };
    let viewer = Id::parse(VIEWER).unwrap();
    snoozed::classify(&db).unwrap();
    let page = inbox::page(&db, ORG, &viewer, query).unwrap();
    assert_eq!(
        page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
        [80, 90]
    );
    db.execute(
        "UPDATE message_recipient_states SET snoozed_until = NULL
         WHERE organization_id = ?1 AND origin_sequence = 90",
        [ORG],
    )
    .unwrap();
    let page = inbox::page(&db, ORG, &viewer, query).unwrap();
    assert_eq!(
        page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
        [80, 90]
    );
}

#[test]
fn announcement_deliveries_survive_filtered_inbox_and_snoozed_pages() {
    let (db, _dir) = fixture(2);
    let viewer = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    db.execute(
        "UPDATE message_recipient_states
            SET delivered_because = 'announcement',
                state = CASE origin_sequence WHEN 1 THEN 'unread' ELSE 'snoozed' END,
                snoozed_until = CASE origin_sequence WHEN 2 THEN ?2 END
          WHERE organization_id = ?1",
        params![ORG, NOW],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message_attachments
          (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
         SELECT organization_id, id, 'file', 'test-file', 'application/pdf', 12, printf('%064d', 0)
           FROM messages WHERE organization_id = ?1",
        [ORG],
    )
    .unwrap();
    snoozed::classify(&db).unwrap();

    for (state, sequence) in [
        (MessageLifecycleState::Unread, 1),
        (MessageLifecycleState::Snoozed, 2),
    ] {
        let message_id: String = db
            .query_row(
                "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = ?2",
                params![ORG, sequence],
                |row| row.get(0),
            )
            .unwrap();
        let base = InboxQuery {
            state: Some(state),
            ..unread_page()
        };
        let filtered = InboxQuery {
            sender: Some(&sender),
            thread_id: Some(&message_id),
            attachments: AttachmentFilter {
                has_file: Some(true),
                has_image: None,
            },
            ..base
        };
        for query in [
            InboxQuery {
                sender: Some(&sender),
                ..base
            },
            InboxQuery {
                thread_id: Some(&message_id),
                ..base
            },
            InboxQuery {
                attachments: filtered.attachments,
                ..base
            },
            filtered,
            InboxQuery {
                because: Some(org_proto::chat::DeliveredBecause::Announcement),
                ..filtered
            },
        ] {
            let rows = inbox::page(&db, ORG, &viewer, query).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].message.id, message_id);
            assert_eq!(
                rows[0].delivery.delivered_because,
                org_proto::chat::DeliveredBecause::Announcement
            );
        }
        if state == MessageLifecycleState::Snoozed {
            assert_eq!(
                snoozed::order_ids(&db, ORG, &viewer, filtered).unwrap(),
                [message_id]
            );
        }
    }
}

#[test]
fn passive_announcements_are_not_wait_candidates() {
    let (db, _dir) = fixture(4);
    let viewer = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    db.execute(
        "UPDATE messages SET kind = 'announcement',
             priority = CASE WHEN origin_sequence = 2 THEN 'urgent' ELSE 'normal' END
         WHERE organization_id = ?1",
        [ORG],
    )
    .unwrap();
    db.execute(
        "UPDATE message_recipient_states SET state = 'unread',
             delivered_because = CASE WHEN origin_sequence = 4 THEN 'mention' ELSE 'announcement' END
         WHERE organization_id = ?1",
        [ORG],
    ).unwrap();
    // All passive rows remain in the ordinary inbox, but the oldest wait candidate is the
    // mention unless the urgent announcement actually came from the verified owner.
    assert_eq!(
        inbox::page(&db, ORG, &viewer, unread_page()).unwrap().len(),
        4
    );
    let peek = |owner| {
        inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner,
                from: None,
                urgent_only: false,
                after_seq: None,
                now_utc: NOW,
            },
        )
        .unwrap()
        .current
        .unwrap()
        .local_seq
    };
    assert_eq!(peek(&viewer), 4);
    assert_eq!(peek(&sender), 2);
}

#[test]
fn peek_after_seq_skips_seen_unread_and_returns_strictly_newer() {
    let (db, _dir) = fixture(4);
    let viewer = Id::parse(VIEWER).unwrap();
    let peek = |after_seq| {
        inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner: &viewer,
                from: None,
                urgent_only: false,
                after_seq,
                now_utc: NOW,
            },
        )
        .unwrap()
        .current
        .map(|row| row.local_seq)
    };
    assert_eq!(peek(None), Some(1));
    assert_eq!(peek(Some(1)), Some(2));
    assert_eq!(peek(Some(3)), Some(4));
    assert_eq!(peek(Some(4)), None);
}

#[test]
fn snoozed_pages_seek_deadlines_and_filtered_offsets() {
    let viewer = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE message_recipient_states SET state = 'snoozed',
               delivered_because = CASE WHEN origin_sequence <= 6 THEN 'mention' ELSE delivered_because END,
               snoozed_until = CASE origin_sequence
                 WHEN 1 THEN '2026-12-01T04:00:00+04:00'
                 WHEN 2 THEN '2026-12-01T00:00:00.0009Z'
                 WHEN 3 THEN '2026-12-01t00:00:00.001z'
                 WHEN 4 THEN '2026-12-01T00:00:01Z'
                 WHEN 5 THEN NULL
                 WHEN 6 THEN '000-malformed'
                 ELSE '2026-12-02T00:00:00.000Z' END
             WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER],
        )
        .unwrap();
        snoozed::classify(&db).unwrap();
        let latest = InboxQuery {
            state: Some(MessageLifecycleState::Snoozed),
            limit: 4,
            ..unread_page()
        };
        let filtered = InboxQuery {
            because: Some(org_proto::chat::DeliveredBecause::Mention),
            sender: Some(&sender),
            attachments: AttachmentFilter {
                has_image: Some(false),
                has_file: Some(false),
            },
            cursor: Some(1),
            limit: 2,
            ..latest
        };
        let steps = profile_steps(&mut db);
        for (query, expected) in [
            (latest, &[2, 1, 3, 4][..]),
            (filtered, &[1, 3][..]),
            (
                InboxQuery {
                    cursor: Some(3),
                    ..filtered
                },
                &[4, 6][..],
            ),
            (
                InboxQuery {
                    cursor: Some(5),
                    ..filtered
                },
                &[5][..],
            ),
        ] {
            assert_eq!(
                inbox::page(&db, ORG, &viewer, query)
                    .unwrap()
                    .iter()
                    .map(|row| row.local_seq)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] < costs[0] + 1_500, "{costs:?}");
}

#[test]
fn snoozed_order_matches_every_offset_page_and_ignores_the_cursor() {
    let (db, _dir) = fixture(400);
    db.execute(
        "UPDATE message_recipient_states SET state = 'snoozed',
           delivered_because = CASE WHEN origin_sequence % 3 = 0 THEN 'mention' ELSE delivered_because END,
           snoozed_until = CASE
             WHEN origin_sequence % 7 = 0 THEN NULL
             WHEN origin_sequence % 11 = 0 THEN 'imported-invalid'
             ELSE printf('2026-12-%02dT00:00:00Z', 1 + origin_sequence % 5) END
         WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence <= 150",
        params![ORG, VIEWER],
    )
    .unwrap();
    // After snoozing, every ninth message gets another sender and messages 32 and 52 join
    // message 12's thread, so the snoozed projection must follow its history updates.
    db.execute_batch(&format!(
        "UPDATE messages SET sender_employee_id = '{VIEWER}'
           WHERE organization_id = '{ORG}' AND origin_sequence <= 150 AND origin_sequence % 9 = 0;
         UPDATE messages SET thread_root_id = (SELECT id FROM messages
             WHERE organization_id = '{ORG}' AND origin_sequence = 12)
           WHERE organization_id = '{ORG}' AND origin_sequence IN (32, 52);
         UPDATE messaging_local_meta SET local_seq = local_seq WHERE organization_id = '{ORG}';"
    ))
    .unwrap();
    // Images on every fourth message and documents on odd multiples of five never overlap.
    // Message 8 also carries a document, so one message has both kinds.
    db.execute(
        "INSERT INTO message_attachments
            (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
         SELECT organization_id, id, 'file', 'test-file',
           CASE WHEN origin_sequence % 4 = 0 THEN 'image/png' ELSE 'application/pdf' END,
           12, printf('%064d',0)
           FROM messages WHERE organization_id = ?1 AND origin_sequence <= 150
            AND (origin_sequence % 4 = 0 OR origin_sequence % 10 = 5)
         UNION ALL
         SELECT organization_id, id, 'document', 'test-document', 'application/pdf', 12,
           printf('%064d',0) FROM messages WHERE organization_id = ?1 AND origin_sequence = 8",
        [ORG],
    )
    .unwrap();
    // Another employee's snoozed deliveries of the same messages stay out of the viewer's order.
    db.execute(
        "INSERT INTO message_recipient_states
           (organization_id,message_id,conversation_id,employee_id,state,snoozed_until,updated_at,
            owner_office_id,origin_incarnation,origin_sequence,org_epoch,org_sequence)
         SELECT organization_id,id,conversation_id,?2,'snoozed','2026-12-01T00:00:00Z',?3,?4,
           'bench',origin_sequence,1,1 FROM messages
          WHERE organization_id = ?1 AND origin_sequence <= 30",
        params![ORG, SENDER, NOW, OFFICE],
    )
    .unwrap();
    snoozed::classify(&db).unwrap();
    let viewer = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    let thread = db
        .query_row(
            "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = 12",
            [ORG],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    let every = InboxQuery {
        state: Some(MessageLifecycleState::Snoozed),
        limit: 40,
        ..unread_page()
    };
    let mentions = InboxQuery {
        because: Some(org_proto::chat::DeliveredBecause::Mention),
        sender: Some(&sender),
        limit: 7,
        ..every
    };
    let without_files = InboxQuery {
        attachments: AttachmentFilter::new(Some(false), Some(false)),
        limit: 9,
        ..every
    };
    let images = InboxQuery {
        attachments: AttachmentFilter::new(Some(true), None),
        limit: 8,
        ..every
    };
    let documents = InboxQuery {
        attachments: AttachmentFilter::new(None, Some(true)),
        limit: 4,
        ..every
    };
    let one_thread = InboxQuery {
        thread_id: Some(&thread),
        limit: 1,
        ..every
    };
    for (query, expected) in [
        (every, 150),
        (mentions, 34),
        (without_files, 98),
        (images, 37),
        (documents, 16),
        (one_thread, 3),
    ] {
        let mut paged = Vec::new();
        loop {
            let cursor = Some(paged.len() as u64);
            let page = inbox::page(&db, ORG, &viewer, InboxQuery { cursor, ..query }).unwrap();
            if page.is_empty() {
                break;
            }
            assert!(page.len() <= query.limit);
            paged.extend(page.into_iter().map(|row| row.message.id));
            assert!(paged.len() <= expected);
        }
        assert_eq!(paged.len(), expected);
        let shifted = InboxQuery {
            cursor: Some(9),
            limit: 1,
            ..query
        };
        assert_eq!(
            snoozed::order_ids(&db, ORG, &viewer, shifted).unwrap(),
            paged
        );
    }
    assert_eq!(
        snoozed::order_ids(&db, ORG, &sender, every).unwrap().len(),
        30
    );
    // The projection holds only snoozed deliveries, whatever state the query names.
    let unread = InboxQuery {
        state: Some(MessageLifecycleState::Unread),
        ..every
    };
    assert_eq!(
        snoozed::order_ids(&db, ORG, &viewer, unread).unwrap(),
        snoozed::order_ids(&db, ORG, &viewer, every).unwrap()
    );
}

#[test]
fn old_cursor_seeks_the_delivery_prefix_before_hydrating() {
    let mut costs = Vec::new();
    let conv = conversation_ids().remove(0);
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        let steps = profile_steps(&mut db);
        let page = history::page(
            &db,
            ORG,
            &conv,
            ConversationMessageFilter {
                before_sequence: Some(180),
                ..Default::default()
            },
            true,
            5,
        )
        .unwrap();
        assert_eq!(
            page.iter().map(|msg| msg.local_seq).collect::<Vec<_>>(),
            [80, 100, 120, 140, 160]
        );
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] < costs[0] + 100, "{costs:?}");
}

#[test]
fn recent_wire_cursor_uses_chronological_order_without_scanning_the_older_range() {
    let (mut db, _dir) = fixture(10_000);
    let conv = conversation_ids().remove(0);
    db.execute_batch(&format!(
        "UPDATE messages SET created_at = CASE origin_sequence
               WHEN 9880 THEN '1900-01-01T00:00:00Z'
               WHEN 9980 THEN '2100-01-01T00:00:00Z'
               ELSE '2099-01-01T00:00:00Z' END
          WHERE organization_id = '{ORG}' AND origin_sequence IN (20, 9840, 9860, 9880, 9980);
         UPDATE messaging_local_meta SET local_seq = local_seq
          WHERE organization_id = '{ORG}' AND local_seq IN (20, 9840, 9860, 9880, 9980);"
    ))
    .unwrap();
    let steps = profile_steps(&mut db);
    let page = history::page(
        &db,
        ORG,
        &conv,
        ConversationMessageFilter {
            before_sequence: Some(9900),
            ..Default::default()
        },
        true,
        100,
    )
    .unwrap();
    let sequences: Vec<_> = page.iter().map(|row| row.local_seq).collect();
    let mut expected: Vec<_> = (7900..=9820).step_by(20).collect();
    expected.extend([20, 9840, 9860]);
    assert_eq!(sequences, expected);
    let steps = steps.load(Ordering::Relaxed);
    assert!(
        (1..=7_000).contains(&steps),
        "recent cursor VM steps: {steps}"
    );
}

#[test]
fn mid_history_wire_cursor_does_not_walk_newer_blocks() {
    let conv = conversation_ids().remove(0);
    let mut costs = Vec::new();
    for size in [2_600, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute_batch(&format!(
            "UPDATE messages SET created_at = CASE origin_sequence
                   WHEN 1980 THEN '1900-01-01T00:00:00Z'
                   WHEN 2500 THEN '2100-01-01T00:00:00Z'
                   ELSE '2099-01-01T00:00:00Z' END
              WHERE organization_id = '{ORG}' AND origin_sequence IN (20, 1980, 2500);
             UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = '{ORG}' AND local_seq IN (20, 1980, 2500);"
        ))
        .unwrap();
        let steps = profile_steps(&mut db);
        let page = history::page(
            &db,
            ORG,
            &conv,
            ConversationMessageFilter {
                before_sequence: Some(2_000),
                ..Default::default()
            },
            true,
            5,
        )
        .unwrap();
        let sequences: Vec<_> = page.into_iter().map(|message| message.local_seq).collect();
        assert_eq!(sequences, [1900, 1920, 1940, 1960, 20]);
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] <= costs[0] + 150, "{costs:?}");
}

#[test]
fn mid_history_wire_cursor_seeks_sparse_older_prefix() {
    let conv = conversation_ids().remove(0);
    let mut costs = Vec::new();
    let mut filtered_costs = Vec::new();
    for (size, stride, expected) in [(2_600, 16_384, 2_040), (10_000, 4_096, 8_180)] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq * ?2 WHERE organization_id = ?1",
            params![ORG, stride],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let page = history::page(
            &db,
            ORG,
            &conv,
            ConversationMessageFilter {
                before_sequence: Some(1 << 25),
                ..Default::default()
            },
            true,
            5,
        )
        .unwrap();
        assert!(page
            .iter()
            .map(|row| row.message.origin_sequence)
            .eq((expected - 80..=expected).step_by(20)));
        costs.push(steps.load(Ordering::Relaxed));

        db.execute(
            "INSERT INTO message_attachments
                (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
             SELECT organization_id, id, 'image', 'test-image', 'image/png', 12, printf('%064d',0)
               FROM messages WHERE organization_id = ?1 AND origin_sequence = 20",
            [ORG],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        for before_sequence in [Some(1 << 25), None] {
            let page = history::page(
                &db,
                ORG,
                &conv,
                ConversationMessageFilter {
                    before_sequence,
                    attachments: AttachmentFilter::new(Some(true), Some(false)),
                    top_level_only: true,
                    ..Default::default()
                },
                true,
                5,
            )
            .unwrap();
            assert_eq!(page.len(), 1);
            assert_eq!(page[0].message.origin_sequence, 20);
            assert_eq!(page[0].message.attachments.len(), 1);
        }
        filtered_costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] <= costs[0] + 150, "{costs:?}");
    assert!(
        filtered_costs[1] <= filtered_costs[0] + 150,
        "{filtered_costs:?}"
    );
}

#[test]
fn plain_top_level_page_seeks_past_thread_only_history() {
    let conv = conversation_ids().remove(0);
    let root = format!("01900000-0000-7000-8000-{:012x}", 1020);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET thread_root_id = ?3, also_in_channel = 0
              WHERE organization_id = ?1 AND conversation_id = ?2 AND id <> ?3",
            params![ORG, conv.as_str(), root],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        for before_sequence in [None, Some(1 << 25)] {
            let page = history::page(
                &db,
                ORG,
                &conv,
                ConversationMessageFilter {
                    before_sequence,
                    top_level_only: true,
                    ..Default::default()
                },
                true,
                21,
            )
            .unwrap();
            assert_eq!(page.len(), 1);
            let row = &page[0];
            assert_eq!(row.message.id, root);
            let anchor = MessagePosition {
                created_at: row.message.created_at.clone(),
                local_seq: row.local_seq,
                id: root.clone(),
            };
            for (after_position, total) in [(None, 1), (Some(&anchor), 0)] {
                let counted = history::count(
                    &db,
                    ORG,
                    &conv,
                    ConversationMessageFilter {
                        after_position,
                        before_sequence,
                        top_level_only: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(counted, total);
            }
        }
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] <= costs[0] + 150, "{costs:?}");
}

#[test]
fn history_with_a_sparse_image_filter_skips_plain_messages() {
    let conv = conversation_ids().remove(0);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "INSERT INTO message_attachments
                (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
             SELECT organization_id, id, 'image', 'test-image', 'image/png', 12, printf('%064d',0)
               FROM messages WHERE organization_id = ?1 AND origin_sequence = 20",
            [ORG],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let read = |attachments| {
            history::page(
                &db,
                ORG,
                &conv,
                ConversationMessageFilter {
                    before_sequence: Some(u64::try_from(size).unwrap()),
                    attachments,
                    ..Default::default()
                },
                true,
                2,
            )
            .unwrap()
        };
        let image = AttachmentFilter::new(Some(true), Some(false));
        let file = AttachmentFilter::new(Some(false), Some(true));
        let page = read(image);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].local_seq, 20);
        assert_eq!(page[0].message.attachments.len(), 1);
        costs.push(steps.load(Ordering::Relaxed));
        db.execute(
            "UPDATE message_attachments SET media_type = 'text/plain'",
            [],
        )
        .unwrap();
        assert!(read(image).is_empty());
        assert_eq!(read(file)[0].local_seq, 20);
        db.execute("DELETE FROM message_attachments", []).unwrap();
        assert!(read(file).is_empty());
    }
    assert!(costs[1] < costs[0] + 900, "{costs:?}");
}

fn profile_steps(db: &mut Connection) -> Arc<AtomicUsize> {
    // SQLite counts VM steps over the lifetime of the prepared statement.
    db.flush_prepared_statement_cache();
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&steps);
    db.trace_v2(
        TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(move |event: rusqlite::trace::TraceEvent<'_>| {
            if let rusqlite::trace::TraceEvent::Profile(statement, _) = event {
                let steps = usize::try_from(statement.get_status(StatementStatus::VmStep)).unwrap();
                counter.fetch_add(steps, Ordering::Relaxed);
            }
        }),
    )
    .unwrap();
    steps
}

#[test]
fn participant_thread_page_seeks_without_enumerating_unrelated_mailbox_history() {
    let viewer = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    let other_sender = Id::parse(OFFICE).unwrap();
    let root = format!("01900000-0000-7000-8000-{:012x}", 1001);
    let mut costs = Vec::new();
    let mut inbox_costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        // The newest items in this thread belong to a different participant.
        db.execute(
            "INSERT INTO messaging_employees VALUES (?1, ?2)",
            params![ORG, other_sender.as_str()],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET thread_root_id = ?2,
                 sender_employee_id = CASE WHEN origin_sequence > 221 THEN ?3 ELSE sender_employee_id END
             WHERE organization_id = ?1 AND origin_sequence >= 21 AND origin_sequence % 20 = 1",
            params![ORG, root, other_sender.as_str()],
        )
        .unwrap();
        db.execute(
            "DELETE FROM message_recipient_states
             WHERE organization_id = ?1 AND employee_id = ?2
               AND origin_sequence > 221 AND origin_sequence % 20 = 1",
            params![ORG, VIEWER],
        )
        .unwrap();
        // Publishing the local sequence refreshes the derived thread key.
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq
             WHERE organization_id = ?1 AND local_seq >= 21 AND local_seq % 20 = 1",
            [ORG],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread'
             WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence IN (181, 201)",
            params![ORG, VIEWER],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let query = MailboxHeaderQuery {
            inbox: None,
            participant: Some(&viewer),
            sender: None,
            thread_id: Some(&root),
            unread_only: false,
            include_snoozed: false,
            cursor: Some(u64::try_from(size + 1).unwrap()),
            limit: 5,
        };
        let page = mailbox::headers(&db, ORG, query).unwrap();
        costs.push(steps.load(Ordering::Relaxed));
        assert_eq!(
            page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
            [221, 201, 181, 161, 141]
        );
        assert_eq!(
            mailbox::headers(
                &db,
                ORG,
                MailboxHeaderQuery {
                    participant: Some(&sender),
                    ..query
                }
            )
            .unwrap(),
            page
        );
        let other_page = mailbox::headers(
            &db,
            ORG,
            MailboxHeaderQuery {
                participant: Some(&other_sender),
                ..query
            },
        )
        .unwrap();
        assert_eq!(other_page.len(), 5);
        assert!(other_page.iter().all(|row| row.local_seq > 221));
        steps.store(0, Ordering::Relaxed);
        let inbox = MailboxHeaderQuery {
            inbox: Some(&viewer),
            participant: None,
            include_snoozed: true,
            ..query
        };
        assert_eq!(mailbox::headers(&db, ORG, inbox).unwrap(), page);
        let unread = mailbox::headers(
            &db,
            ORG,
            MailboxHeaderQuery {
                sender: Some(SENDER),
                unread_only: true,
                include_snoozed: false,
                ..inbox
            },
        )
        .unwrap();
        assert_eq!(
            unread.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
            [201, 181]
        );
        inbox_costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] < costs[0] + 1_500, "{costs:?}");
    assert!(inbox_costs[1] < inbox_costs[0] + 1_500, "{inbox_costs:?}");
}

#[test]
fn owner_thread_pages_seek_the_first_recipient_lifecycle() {
    let conv = conversation_ids().remove(0);
    let root = format!("01900000-0000-7000-8000-{:012x}", 1020);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET thread_root_id = ?3
              WHERE organization_id = ?1 AND conversation_id = ?2 AND id <> ?3",
            params![ORG, conv.as_str(), root],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = ?1 AND local_seq > 20 AND local_seq % 20 = 0",
            [ORG],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states SET state = 'snoozed'
              WHERE organization_id = ?1 AND conversation_id = ?2 AND message_id <> ?3",
            params![ORG, conv.as_str(), root],
        )
        .unwrap();
        db.execute(
            "DELETE FROM message_recipient_states WHERE organization_id = ?1 AND message_id = ?2",
            params![ORG, root],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        for unread_only in [false, true] {
            let page = mailbox::headers(
                &db,
                ORG,
                MailboxHeaderQuery {
                    inbox: None,
                    participant: None,
                    sender: None,
                    thread_id: Some(&root),
                    unread_only,
                    include_snoozed: false,
                    cursor: None,
                    limit: 5,
                },
            )
            .unwrap();
            assert_eq!(page.len(), 1);
            assert_eq!(page[0].id, root);
        }
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] <= costs[0] + 150, "{costs:?}");
}

#[test]
fn unthreaded_participant_pages_seek_by_delivery_sequence_and_lifecycle() {
    let viewer = Id::parse(VIEWER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        let [first_unread, second_unread, snoozed] =
            [196, 198, 199].map(|seq| format!("01900000-0000-7000-8000-{:012x}", seq + 1000));
        let steps = profile_steps(&mut db);
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread'
             WHERE organization_id = ?1 AND employee_id = ?2 AND message_id IN (?3, ?4)",
            params![ORG, VIEWER, first_unread, second_unread],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states SET state = 'snoozed', snoozed_until = ?4
             WHERE organization_id = ?1 AND employee_id = ?2 AND message_id = ?3",
            params![ORG, VIEWER, snoozed, NOW],
        )
        .unwrap();
        let mut measured = vec![steps.swap(0, Ordering::Relaxed)];
        for (unread_only, include_snoozed, expected) in [
            (false, true, vec![199, 198, 197, 196, 195]),
            (false, false, vec![198, 197, 196, 195, 194]),
            (true, false, vec![198, 196]),
        ] {
            let query = MailboxHeaderQuery {
                inbox: None,
                participant: Some(&viewer),
                sender: None,
                thread_id: None,
                unread_only,
                include_snoozed,
                cursor: Some(200),
                limit: 5,
            };
            let page = mailbox::headers(&db, ORG, query).unwrap();
            assert_eq!(
                page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
                expected
            );
            measured.push(steps.swap(0, Ordering::Relaxed));
        }
        db.execute(
            "UPDATE message_recipient_states SET state = 'done'
              WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence > ?3 - 40",
            params![ORG, VIEWER, size],
        )
        .unwrap();
        db.execute(
            "DELETE FROM message_recipient_states
              WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence = 197",
            params![ORG, VIEWER],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        for (inbox, cursor, expected) in [
            (None, None, &[198, 197][..]),
            (None, Some(197), &[196]),
            (Some(&viewer), None, &[198, 196]),
            (Some(&viewer), Some(196), &[]),
        ] {
            let page = mailbox::headers(
                &db,
                ORG,
                MailboxHeaderQuery {
                    inbox,
                    participant: None,
                    sender: None,
                    thread_id: None,
                    unread_only: true,
                    include_snoozed: false,
                    cursor,
                    limit: 2,
                },
            )
            .unwrap();
            assert_eq!(
                page.iter().map(|row| row.local_seq).collect::<Vec<_>>(),
                expected
            );
            measured.push(steps.swap(0, Ordering::Relaxed));
        }
        assert!(measured.iter().all(|cost| *cost > 0), "{measured:?}");
        costs.push(measured);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(large <= &(small + 1_500), "{costs:?}");
    }
}

#[test]
fn participant_mailbox_follows_first_recipient_overlap_and_sequence_changes() {
    let (db, _dir) = fixture(100);
    let viewer = Id::parse(VIEWER).unwrap();
    let sender = Id::parse(SENDER).unwrap();
    let conversation = conversation_ids().remove(0);
    let query = MailboxHeaderQuery {
        inbox: None,
        participant: Some(&viewer),
        sender: None,
        thread_id: None,
        unread_only: false,
        include_snoozed: true,
        cursor: Some(21),
        limit: 1,
    };
    let target = mailbox::headers(&db, ORG, query).unwrap().remove(0).id;
    let owner_sees_target = || {
        mailbox::headers(
            &db,
            ORG,
            MailboxHeaderQuery {
                participant: None,
                unread_only: true,
                ..query
            },
        )
        .unwrap()
        .iter()
        .any(|header| header.id == target)
    };
    assert!(!owner_sees_target());
    let read = |participant, cursor| {
        mailbox::headers(
            &db,
            ORG,
            MailboxHeaderQuery {
                participant: Some(participant),
                cursor: Some(cursor),
                ..query
            },
        )
        .unwrap()
    };
    db.execute(
        "INSERT INTO message_recipient_states
            (organization_id, message_id, conversation_id, employee_id,
             state, updated_at, owner_office_id, origin_incarnation, origin_sequence, org_epoch, org_sequence)
         SELECT organization_id, message_id, conversation_id, ?3,
                'unread', updated_at, owner_office_id, origin_incarnation, 500, org_epoch, org_sequence
           FROM message_recipient_states WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, target, SENDER],
    )
    .unwrap();
    assert_ne!(read(&viewer, 21)[0].id, target);
    assert_eq!(read(&sender, 21)[0].id, target);
    assert!(owner_sees_target());
    let memberships: u32 = db
        .query_row(
            "SELECT count(*) FROM messaging_mailbox_participants
             WHERE organization_id = ?1 AND message_id = ?2",
            params![ORG, target],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(memberships, 1);
    db.execute(
        "DELETE FROM message_recipient_states WHERE organization_id = ?1 AND message_id = ?2 AND employee_id = ?3",
        params![ORG, target, SENDER],
    )
    .unwrap();
    assert_eq!(read(&viewer, 21)[0].id, target);
    assert!(!owner_sees_target());
    db.execute(
        "DELETE FROM message_recipient_states WHERE organization_id = ?1 AND message_id = ?2 AND employee_id = ?3",
        params![ORG, target, VIEWER],
    )
    .unwrap();
    assert_ne!(read(&viewer, 21)[0].id, target);
    assert_eq!(read(&conversation, 21)[0].id, target);
    assert!(owner_sees_target());
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 125 WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, target],
    )
    .unwrap();
    assert!(read(&conversation, 125).is_empty());
    let after = read(&conversation, 126).remove(0);
    assert_eq!(after.id, target);
    assert_eq!(after.local_seq, 125);
    let tied = read(&sender, 20).remove(0).id;
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 125 WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, tied],
    )
    .unwrap();
    let page = mailbox::headers(
        &db,
        ORG,
        MailboxHeaderQuery {
            participant: Some(&sender),
            cursor: Some(126),
            limit: 2,
            ..query
        },
    )
    .unwrap();
    assert_eq!(
        page.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        [target.as_str(), tied.as_str()]
    );
    assert!(read(&sender, 125).iter().all(|row| row.local_seq < 125));
}

#[test]
fn watcher_seeks_to_the_judged_watermark_before_loading_context() {
    let mut costs = Vec::new();
    let mut unordered_costs = Vec::new();
    let mut judged_growth_costs = Vec::new();
    let mut inversion_costs = Vec::new();
    let conv = conversation_ids().remove(0);
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        let steps = profile_steps(&mut db);
        let midpoint = u64::try_from(size / 2).unwrap();
        let watermarks = [(format!("{OFFICE}:bench"), midpoint)].into();
        let messages = watcher::candidates(
            &db,
            ORG,
            &conv,
            ChannelWatchQuery {
                watermarks: &watermarks,
                open_questions: &[],
                context_limit: 2,
                per_origin_limit: 2,
                pending_limit: None,
            },
        )
        .unwrap();
        let sequences: Vec<_> = messages.iter().map(|msg| msg.origin_sequence).collect();
        assert_eq!(
            sequences,
            [midpoint, midpoint - 20, midpoint + 20, midpoint + 40]
        );
        costs.push(steps.swap(0, Ordering::Relaxed));

        db.execute(
            "UPDATE messages SET created_at = '2024-01-01T00:00:00.000Z'
             WHERE organization_id = ?1 AND origin_sequence = 40",
            [ORG],
        )
        .unwrap();
        inversion_costs.push(steps.swap(0, Ordering::Relaxed));
        let watermarks = [(format!("{OFFICE}:bench"), 60)].into();
        let messages = watcher::candidates(
            &db,
            ORG,
            &conv,
            ChannelWatchQuery {
                watermarks: &watermarks,
                open_questions: &[],
                context_limit: 2,
                per_origin_limit: 2,
                pending_limit: None,
            },
        )
        .unwrap();
        assert!(messages
            .iter()
            .map(|message| message.origin_sequence)
            .eq([60, 20, 80, 100]));
        unordered_costs.push(steps.load(Ordering::Relaxed));

        let midpoint_sql = i64::try_from(midpoint).unwrap();
        db.execute(
            "UPDATE messages SET created_at = CASE WHEN origin_sequence = ?3
                    THEN '2050-01-01T00:00:00.000Z' ELSE '2040-01-01T00:00:00.000Z' END
              WHERE organization_id = ?1 AND origin_sequence IN (20, ?2, ?3)",
            params![ORG, midpoint_sql - 20, midpoint_sql + 20],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        let watermarks = [(format!("{OFFICE}:bench"), midpoint)].into();
        let messages = watcher::candidates(
            &db,
            ORG,
            &conv,
            ChannelWatchQuery {
                watermarks: &watermarks,
                open_questions: &[],
                context_limit: 2,
                per_origin_limit: 2,
                pending_limit: None,
            },
        )
        .unwrap();
        assert!(messages.iter().map(|message| message.origin_sequence).eq([
            midpoint - 20,
            20,
            midpoint + 20,
            midpoint + 40
        ]));
        judged_growth_costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] < costs[0] + 100, "{costs:?}");
    assert!(
        inversion_costs[1] < inversion_costs[0] + 1_500,
        "{inversion_costs:?}"
    );
    assert!(
        judged_growth_costs[1] < judged_growth_costs[0] + 1_500,
        "{judged_growth_costs:?}"
    );
    assert!(
        unordered_costs[1] < unordered_costs[0] + 100,
        "{unordered_costs:?}"
    );
}

#[test]
fn watcher_batches_judged_and_pending_origins() {
    let conversation = conversation_ids().remove(0);
    let mut statements = Vec::new();
    let mut active_statements = Vec::new();
    for count in [2_i64, 32] {
        let (mut db, _dir) = fixture(1_000);
        db.execute(
            "UPDATE messages SET origin_incarnation = printf('completed-%d', origin_sequence)
              WHERE organization_id = ?1 AND conversation_id = ?2 AND origin_sequence <= ?3",
            params![ORG, conversation.as_str(), count * 20],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET created_at = CASE WHEN origin_sequence = 960
                THEN '2024-01-01T00:00:00.000Z' ELSE '2030-01-01T00:00:00.000Z' END
              WHERE organization_id = ?1 AND origin_sequence IN (20, 960, 980)",
            [ORG],
        )
        .unwrap();
        let mut watermarks: std::collections::BTreeMap<_, _> = (1..=count)
            .map(|index| {
                let sequence = index * 20;
                (
                    format!("{OFFICE}:completed-{sequence}"),
                    u64::try_from(sequence).unwrap(),
                )
            })
            .collect();
        watermarks.insert(format!("{OFFICE}:bench"), 980);
        let counter = Arc::new(AtomicUsize::new(0));
        let trace = Arc::clone(&counter);
        db.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |_: rusqlite::trace::TraceEvent<'_>| {
                trace.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        let messages = watcher::candidates(
            &db,
            ORG,
            &conversation,
            ChannelWatchQuery {
                watermarks: &watermarks,
                open_questions: &[],
                context_limit: 2,
                per_origin_limit: 2,
                pending_limit: None,
            },
        )
        .unwrap();
        assert!(messages
            .iter()
            .map(|message| message.origin_sequence)
            .eq([980, 20, 1_000]));
        statements.push(counter.swap(0, Ordering::Relaxed));
        let pending_watermarks = [(format!("{OFFICE}:bench"), 980)].into();
        let pending = watcher::candidates(
            &db,
            ORG,
            &conversation,
            ChannelWatchQuery {
                watermarks: &pending_watermarks,
                open_questions: &[],
                context_limit: 0,
                per_origin_limit: 2,
                pending_limit: Some(1),
            },
        )
        .unwrap();
        assert!(pending
            .iter()
            .map(|message| message.origin_sequence)
            .eq([40]));
        active_statements.push(counter.load(Ordering::Relaxed));
    }
    assert!(statements[0] > 0);
    assert_eq!(statements[0], statements[1], "{statements:?}");
    assert!(active_statements[0] > 0);
    assert_eq!(
        active_statements[0], active_statements[1],
        "{active_statements:?}"
    );
}

#[test]
fn catchup_skips_long_self_authored_history_before_selecting_the_page() {
    let conversation = conversation_ids().remove(0);
    let caller = Id::parse(SENDER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        let steps = profile_steps(&mut db);
        let filter = ConversationMessageFilter {
            skip_sender: Some(&caller),
            ..ConversationMessageFilter::default()
        };
        let page = |filter| history::page(&db, ORG, &conversation, filter, false, 2).unwrap();
        let count = |filter| history::count(&db, ORG, &conversation, filter).unwrap();
        let top_level = ConversationMessageFilter {
            top_level_only: true,
            ..filter
        };
        db.execute(
            "INSERT INTO message_attachments
                (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
             SELECT organization_id, id, 'image', 'test-image', 'image/png', 12, printf('%064d',0)
               FROM messages WHERE organization_id = ?1 AND conversation_id = ?2",
            params![ORG, conversation.as_str()],
        )
        .unwrap();
        let images = ConversationMessageFilter {
            attachments: AttachmentFilter::new(Some(true), Some(false)),
            ..top_level
        };
        let mut empty_costs = Vec::new();
        for (shape, sender_index) in [
            (filter, "messaging_history_sender_order"),
            (top_level, "messaging_history_sender_order_top_level"),
            (images, "messaging_history_sender_by_facet"),
        ] {
            let (sql, args) =
                history::sender_key_statement(ORG, &conversation, &caller, shape, false, 2)
                    .unwrap();
            let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan = statement
                .query_map(params_from_iter(args.iter()), |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert!(
                plan.iter().any(|line| line.contains(sender_index)),
                "{plan:?}"
            );
            assert!(
                !plan.iter().any(|line| line.contains("USE TEMP B-TREE")),
                "{plan:?}"
            );
            steps.store(0, Ordering::Relaxed);
            assert!(page(shape).is_empty());
            assert_eq!(count(shape), 0);
            empty_costs.push(steps.swap(0, Ordering::Relaxed));
        }

        let timestamp = "2030-01-01T00:00:00.000Z";
        db.execute(
            "UPDATE messages SET
               sender_employee_id = CASE WHEN origin_sequence = 40 THEN ?2 END,
               sender_kind = CASE WHEN origin_sequence = 40 THEN 'employee' ELSE 'office' END,
               sender_office_id = CASE WHEN origin_sequence = 20 THEN ?3 END,
               created_at = ?4
              WHERE organization_id = ?1 AND origin_sequence IN (20, 40)",
            params![ORG, VIEWER, OFFICE, timestamp],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = ?1 AND local_seq IN (20, 40)",
            [ORG],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        let first = page(filter);
        assert!(first.iter().map(|message| message.local_seq).eq([20, 40]));
        assert_eq!(count(filter), 2);
        let marker = MessagePosition {
            created_at: timestamp.to_owned(),
            local_seq: first[0].local_seq,
            id: first[0].message.id.clone(),
        };
        let after = ConversationMessageFilter {
            after_position: Some(&marker),
            ..filter
        };
        assert!(page(after).iter().map(|message| message.local_seq).eq([40]));
        assert_eq!(count(after), 1);
        let after_images = ConversationMessageFilter {
            after_position: Some(&marker),
            ..images
        };
        assert!(page(after_images)
            .iter()
            .map(|message| message.local_seq)
            .eq([40]));
        assert_eq!(count(after_images), 1);
        let after_time = ConversationMessageFilter {
            after_time: Some(timestamp),
            ..filter
        };
        assert!(page(after_time).is_empty());
        assert_eq!(count(after_time), 0);
        empty_costs.push(steps.swap(0, Ordering::Relaxed));
        db.execute(
            "UPDATE messages SET thread_root_id = (SELECT id FROM messages
                 WHERE organization_id = ?1 AND origin_sequence = 40),
                 sender_employee_id = ?3, sender_kind = 'employee', sender_office_id = NULL,
                 also_in_channel = 0
              WHERE organization_id = ?1 AND conversation_id = ?2 AND origin_sequence != 40",
            params![ORG, conversation.as_str(), VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq WHERE organization_id = ?1
              AND message_id IN (SELECT id FROM messages WHERE organization_id = ?1
                                 AND conversation_id = ?2)",
            params![ORG, conversation.as_str()],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        assert!(page(top_level)
            .iter()
            .map(|message| message.local_seq)
            .eq([40]));
        assert_eq!(count(top_level), 1);
        empty_costs.push(steps.swap(0, Ordering::Relaxed));
        db.execute(
            "DELETE FROM message_attachments WHERE organization_id = ?1 AND message_id IN (
                SELECT id FROM messages WHERE organization_id = ?1 AND conversation_id = ?2
                  AND origin_sequence NOT IN (20, 40))",
            params![ORG, conversation.as_str()],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        let visible_images = page(images);
        assert!(visible_images
            .iter()
            .map(|message| message.local_seq)
            .eq([40]));
        assert_eq!(count(images), 1);
        let thread_images = ConversationMessageFilter {
            top_level_only: false,
            thread_id: Some(&visible_images[0].message.id),
            ..images
        };
        assert!(page(thread_images)
            .iter()
            .map(|message| message.local_seq)
            .eq([20, 40]));
        assert_eq!(count(thread_images), 2);
        empty_costs.push(steps.load(Ordering::Relaxed));
        db.execute(
            "UPDATE messages SET also_in_channel = 1 WHERE organization_id = ?1 AND origin_sequence = 20",
            [ORG],
        )
        .unwrap();
        assert!(page(top_level)
            .iter()
            .map(|message| message.local_seq)
            .eq([20, 40]));
        assert_eq!(count(top_level), 2);
        costs.push(empty_costs);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*large > 0 && *large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn history_count_uses_projected_senders_and_keeps_the_top_level_filter() {
    let (mut db, _dir) = fixture(10_000);
    let conv = conversation_ids().remove(0);
    let caller = Id::parse(SENDER).unwrap();
    db.execute(
        "UPDATE messages
            SET sender_employee_id = CASE WHEN origin_sequence % 80 = 0 THEN ?2 END,
                sender_kind = CASE WHEN origin_sequence % 80 = 0 THEN 'employee' ELSE 'office' END,
                sender_office_id = CASE WHEN origin_sequence % 80 != 0 THEN ?3 END
          WHERE organization_id = ?1 AND origin_sequence % 40 = 0",
        params![ORG, VIEWER, OFFICE],
    )
    .unwrap();
    db.execute(
        "UPDATE messages
            SET thread_root_id = (SELECT root.id FROM messages root
                 WHERE root.organization_id = ?1 AND root.origin_sequence = 160),
                also_in_channel = (origin_sequence = 280)
          WHERE organization_id = ?1 AND origin_sequence IN (240, 280)",
        [ORG],
    )
    .unwrap();
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = local_seq
          WHERE organization_id = ?1 AND local_seq % 40 = 0",
        [ORG],
    )
    .unwrap();
    let anchor = db
        .query_row(
            "SELECT created_at, id FROM messages WHERE organization_id = ?1 AND origin_sequence = 200",
            [ORG],
            |row| {
                Ok(MessagePosition {
                    created_at: row.get(0)?,
                    local_seq: 200,
                    id: row.get(1)?,
                })
            },
        )
        .unwrap();
    let filter = ConversationMessageFilter {
        after_position: Some(&anchor),
        before_sequence: Some(9_801),
        skip_sender: Some(&caller),
        ..Default::default()
    };
    let steps = profile_steps(&mut db);
    assert_eq!(history::count(&db, ORG, &conv, filter).unwrap(), 240);
    let count_steps = steps.load(Ordering::Relaxed);
    assert!((1..=7_000).contains(&count_steps), "{count_steps} steps");
    assert_eq!(
        history::count(
            &db,
            ORG,
            &conv,
            ConversationMessageFilter {
                top_level_only: true,
                ..filter
            }
        )
        .unwrap(),
        239
    );
}

#[test]
fn history_seeks_a_rare_pair_of_attachment_flags() {
    let conv = conversation_ids().remove(0);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "INSERT INTO message_attachments
                (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256)
             SELECT organization_id, id, 'image', 'test-image', 'image/png', 12, printf('%064d',0)
               FROM messages WHERE organization_id = ?1 AND conversation_id = ?2
             UNION ALL
             SELECT organization_id, id, 'file', 'test-file', 'text/plain', 12, printf('%064d',0)
               FROM messages WHERE organization_id = ?1 AND origin_sequence = 20",
            params![ORG, conv.as_str()],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let page = history::page(
            &db,
            ORG,
            &conv,
            ConversationMessageFilter {
                before_sequence: Some(u64::try_from(size).unwrap()),
                attachments: AttachmentFilter::new(Some(true), Some(true)),
                ..Default::default()
            },
            true,
            2,
        )
        .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].local_seq, 20);
        assert_eq!(page[0].message.attachments.len(), 2);
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] < costs[0] + 900, "{costs:?}");
}

#[test]
fn idle_watcher_seeks_past_thread_only_replies() {
    let mut costs = Vec::new();
    let conv = conversation_ids().remove(0);
    let watermarks = [(format!("{OFFICE}:bench"), 20)].into();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET thread_root_id = (SELECT id FROM messages
               WHERE organization_id = ?1 AND conversation_id = ?2 AND origin_sequence = 20)
             WHERE organization_id = ?1 AND conversation_id = ?2 AND origin_sequence > 20",
            params![ORG, conv.as_str()],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let messages = watcher::candidates(
            &db,
            ORG,
            &conv,
            ChannelWatchQuery {
                watermarks: &watermarks,
                open_questions: &[],
                context_limit: 2,
                per_origin_limit: 2,
                pending_limit: None,
            },
        )
        .unwrap();
        assert!(messages.is_empty());
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] < costs[0] + 100, "{costs:?}");
}

#[test]
fn notification_scan_hydrates_only_unread_or_eligible_snoozes() {
    let (db, _dir) = fixture(11);
    let viewer = Id::parse(VIEWER).unwrap();
    for (sequence, deadline, after_task) in [
        (1, Some("2026-11-29T00:00:01Z"), false),
        (2, Some("2026-11-28T19:00:00-05:00"), false),
        (3, Some("invalid deadline"), false),
        (4, None, true),
        (5, Some("2026-11-29T00:00:01Z"), true),
        (6, None, false),
        (7, Some("2026-11-29T00:00:00.001Z"), false),
        (8, Some("2026-11-29T00:00:00.000Z"), true),
        (9, Some("now"), false),
        (10, Some("1969-12-31T23:59:59Z"), false),
    ] {
        assert_eq!(
            db.execute(
                "UPDATE message_recipient_states
                  SET state = 'snoozed', snoozed_until = ?4, snooze_after_task = ?5
                  WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence = ?3",
                params![ORG, VIEWER, sequence, deadline, after_task],
            )
            .unwrap(),
            1
        );
    }
    let now = Some(1_795_910_400_000); // NOW in Unix milliseconds.
    for classify in [false, true] {
        if classify {
            snoozed::classify(&db).unwrap();
        }
        for (after_task, now_ms, expected) in [
            (false, now, &[2, 3, 8, 9, 10, 11][..]),
            (true, now, &[2, 3, 4, 5, 8, 9, 10, 11][..]),
            (false, None, &[1, 2, 3, 5, 7, 8, 9, 10, 11][..]),
        ] {
            let mut ids = Vec::new();
            inbox::visit_notification_deliveries(
                &db,
                ORG,
                &viewer,
                SnoozeWakeQuery { after_task, now_ms },
                false,
                "9999-12-31T23:59:59Z",
                &mut |row| ids.push(row.delivery.origin_sequence),
            )
            .unwrap();
            ids.sort_unstable();
            assert_eq!(ids, expected);
        }
    }
}

#[test]
fn notification_scan_filters_unread_before_hydrating_a_due_sweep() {
    let viewer = Id::parse(VIEWER).unwrap();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET created_at = CASE WHEN origin_sequence IN (4, 5)
                           THEN '2026-11-28T00:00:00Z' ELSE ?2 END,
                 priority = CASE WHEN origin_sequence = 3 THEN 'high' ELSE 'normal' END
               WHERE organization_id = ?1",
            params![ORG, NOW],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states
                SET state = CASE WHEN origin_sequence = 1 THEN 'snoozed' ELSE 'unread' END,
                    snoozed_until = CASE WHEN origin_sequence = 1 THEN ?3 END,
                    triaged_at = CASE WHEN origin_sequence = 4 THEN ?3 END
              WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER, NOW],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let scan = |after_task, urgent_only| {
            let mut sequences = Vec::new();
            inbox::visit_notification_deliveries(
                &db,
                ORG,
                &viewer,
                SnoozeWakeQuery {
                    after_task,
                    now_ms: Some(1_795_910_400_000),
                },
                urgent_only,
                NOW,
                &mut |row| sequences.push(row.delivery.origin_sequence),
            )
            .unwrap();
            sequences.sort_unstable();
            sequences
        };
        assert_eq!(scan(false, false), [1, 3, 5]);
        let sweep_cost = steps.swap(0, Ordering::Relaxed);
        assert_eq!(scan(false, true), [1, 3]);
        assert_eq!(scan(true, true), [1, 3]);
        costs.push([sweep_cost, steps.load(Ordering::Relaxed)]);
        assert_eq!(scan(true, false).len(), usize::try_from(size).unwrap());
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn notification_scan_seeks_past_future_snoozes() {
    let (mut db, _dir) = fixture(10_000);
    let viewer = Id::parse(VIEWER).unwrap();
    let mut costs = Vec::new();
    for first in [9_500, 1] {
        db.execute(
            "UPDATE message_recipient_states
             SET state = 'snoozed', snoozed_until = '2026-11-28T19:00:00.001-05:00'
             WHERE organization_id = ?1 AND employee_id = ?2 AND state <> 'unread'
               AND origin_sequence >= ?3",
            params![ORG, VIEWER, first],
        )
        .unwrap();
        snoozed::classify(&db).unwrap();
        let steps = profile_steps(&mut db);
        let mut sequences = Vec::new();
        inbox::visit_notification_deliveries(
            &db,
            ORG,
            &viewer,
            SnoozeWakeQuery {
                after_task: true,
                now_ms: Some(1_795_910_400_000),
            },
            false,
            NOW,
            &mut |row| sequences.push(row.delivery.origin_sequence),
        )
        .unwrap();
        sequences.sort_unstable();
        assert!(sequences.into_iter().eq(9_961..=10_000));
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[1] <= costs[0] + 150, "{costs:?}");
}

#[test]
fn unread_peek_seeks_due_expirations_without_scanning_live_deliveries() {
    let viewer = Id::parse(VIEWER).unwrap();
    let id = |sequence| format!("01900000-0000-7000-8000-{:012x}", sequence + 1000);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread'
              WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET expires_at = '2030-01-01T00:00:00.000Z'
              WHERE organization_id = ?1",
            [ORG],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let peek = |now| {
            inbox::peek(
                &db,
                &unread::UnreadPeekQuery {
                    scope: ORG,
                    employee: &viewer,
                    owner: &viewer,
                    from: Some(SENDER),
                    urgent_only: false,
                    after_seq: None,
                    now_utc: now,
                },
            )
            .unwrap()
        };
        let first = peek("2026-12-01T00:00:01.000Z");
        assert!(first.expired_ids.is_empty());
        assert_eq!(first.current.unwrap().local_seq, 1);
        let future_cost = steps.load(Ordering::Relaxed);

        db.execute(
            "UPDATE messages SET ttl_ms = 8000, expires_at = CASE WHEN origin_sequence = 2
                 THEN 'legacy malformed value' ELSE '2026-12-01T00:00:00.000Z' END
              WHERE organization_id = ?1 AND origin_sequence <= 3",
            [ORG],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states SET expired_waiting_person = 1
              WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence = 3",
            params![ORG, VIEWER],
        )
        .unwrap();
        let grace = peek("2026-12-01T00:00:01.000Z");
        assert_eq!(grace.expired_ids, [id(2)]);
        assert_eq!(grace.current.unwrap().local_seq, 1);
        let due = peek("2026-12-01T00:00:02.000Z");
        assert_eq!(due.expired_ids, [id(1), id(2)]);
        assert_eq!(due.current.unwrap().local_seq, 3);
        let unknown_now = peek("not a time");
        assert_eq!(unknown_now.expired_ids.len(), 100);
        assert_eq!(unknown_now.current.unwrap().local_seq, 3);
        let pre_epoch = peek("1960-01-01T00:00:00.000Z");
        assert_eq!(pre_epoch.expired_ids, unknown_now.expired_ids);
        assert_eq!(pre_epoch.current.unwrap().local_seq, 3);
        db.execute(
            "UPDATE messages SET expires_at = '1969-12-31T23:59:59.999Z'
              WHERE organization_id = ?1 AND origin_sequence = 1",
            [ORG],
        )
        .unwrap();
        let epoch = peek("1970-01-01T00:00:00.000Z");
        assert_eq!(epoch.expired_ids, [id(1), id(2)]);
        assert_eq!(epoch.current.unwrap().local_seq, 3);

        db.execute(
            "UPDATE message_recipient_states SET expired_waiting_person = 0
              WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence = 3",
            params![ORG, VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messages SET expires_at = '2026-12-01T00:00:00.000Z' WHERE organization_id = ?1",
            [ORG],
        )
        .unwrap();
        let expected = (1..=100).map(id).collect::<Vec<_>>();
        steps.store(0, Ordering::Relaxed);
        let due = peek("2026-12-01T00:00:02.000Z");
        assert!(due.current.is_none());
        assert_eq!(due.expired_ids, expected);
        let due_cost = steps.load(Ordering::Relaxed);

        let midpoint = size / 2;
        db.execute(
            "UPDATE messages SET expires_at = '2030-01-01T00:00:00.000Z'
              WHERE organization_id = ?1 AND origin_sequence > ?2",
            params![ORG, midpoint],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        let mixed = peek("2026-12-01T00:00:02.000Z");
        assert_eq!(
            mixed.current.unwrap().local_seq,
            u64::try_from(midpoint + 1).unwrap()
        );
        assert_eq!(mixed.expired_ids, expected);
        costs.push([future_cost, due_cost, steps.load(Ordering::Relaxed)]);

        db.execute(
            "UPDATE messages SET sender_employee_id = ?2, priority = 'high',
               expires_at = '2026-12-01T00:00:00.000Z'
              WHERE organization_id = ?1 AND origin_sequence = ?3",
            params![ORG, VIEWER, midpoint + 1],
        )
        .unwrap();
        let filtered = inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner: &viewer,
                from: Some(VIEWER),
                urgent_only: true,
                after_seq: None,
                now_utc: "2026-12-01T00:00:02.000Z",
            },
        )
        .unwrap();
        assert!(filtered.current.is_none());
        assert_eq!(filtered.expired_ids, [id(midpoint + 1)]);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn catchup_page_seeks_when_each_message_has_a_distinct_sender() {
    let viewer = Id::parse(VIEWER).unwrap();
    let conversation = conversation_ids().remove(0);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "INSERT INTO messaging_employees (organization_id, id)
             SELECT organization_id, printf('01900000-0000-7000-8000-%012x', origin_sequence + 30000)
               FROM messages WHERE organization_id = ?1 AND conversation_id = ?2",
            params![ORG, conversation.as_str()],
        )
        .unwrap();
        db.execute(
            "UPDATE messages
                SET sender_employee_id = printf('01900000-0000-7000-8000-%012x', origin_sequence + 30000)
              WHERE organization_id = ?1 AND conversation_id = ?2",
            params![ORG, conversation.as_str()],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = ?1 AND message_id IN
                (SELECT id FROM messages WHERE organization_id = ?1 AND conversation_id = ?2)",
            params![ORG, conversation.as_str()],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let filter = ConversationMessageFilter {
            skip_sender: Some(&viewer),
            ..Default::default()
        };
        let last = u64::try_from(size).unwrap();
        for (newest, expected) in [
            (false, [20, 40, 60, 80]),
            (true, [last - 60, last - 40, last - 20, last]),
        ] {
            let page = history::page(&db, ORG, &conversation, filter, newest, 4).unwrap();
            assert!(page
                .into_iter()
                .map(|message| message.local_seq)
                .eq(expected));
        }
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[0] > 0 && costs[1] < costs[0] + 1_500, "{costs:?}");
}

#[test]
fn mailbox_and_marked_activity_skip_unrelated_messages() {
    let viewer = Id::parse(VIEWER).unwrap();
    let conversations = [conversation_ids().remove(0)];
    let conv = conversations[0].as_str();
    let message_id = |seq| format!("01900000-0000-7000-8000-{:012x}", seq + 1000);
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET sender_kind = CASE origin_sequence WHEN 1 THEN 'office' ELSE 'employee' END,
               sender_office_id = CASE WHEN origin_sequence = 1 THEN ?2 END,
               sender_employee_id = CASE WHEN origin_sequence = 2 THEN ?3 END
              WHERE organization_id = ?1 AND origin_sequence IN (1, 2)",
            params![ORG, OFFICE, VIEWER],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq WHERE organization_id = ?1 AND local_seq IN (1, 2)",
            [ORG],
        )
        .unwrap();
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread' WHERE organization_id = ?1
              AND employee_id = ?2 AND origin_sequence = 2",
            params![ORG, VIEWER],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let view = MailboxHeaderQuery {
            inbox: Some(&viewer),
            participant: None,
            sender: None,
            thread_id: None,
            unread_only: false,
            include_snoozed: true,
            cursor: None,
            limit: 2,
        };
        let sender_page = |from, unread, cursor| {
            mailbox::headers(
                &db,
                ORG,
                MailboxHeaderQuery {
                    sender: Some(from),
                    unread_only: unread,
                    cursor,
                    ..view
                },
            )
            .unwrap()
            .into_iter()
            .map(|header| header.id)
            .collect::<Vec<_>>()
        };
        assert_eq!(sender_page("office", false, None), [message_id(1)]);
        assert_eq!(sender_page(VIEWER, true, None), [message_id(2)]);
        assert!(sender_page("office", false, Some(1)).is_empty());
        let sender_cost = steps.load(Ordering::Relaxed);

        db.execute(
            "UPDATE message_recipient_states SET state = 'snoozed' WHERE organization_id = ?1
              AND employee_id = ?2 AND origin_sequence > 40",
            params![ORG, VIEWER],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        for sender in [None, Some(SENDER)] {
            let headers = mailbox::headers(
                &db,
                ORG,
                MailboxHeaderQuery {
                    sender,
                    include_snoozed: false,
                    ..view
                },
            )
            .unwrap();
            assert!(headers
                .into_iter()
                .map(|header| header.id)
                .eq([message_id(40), message_id(39)]));
        }
        let unsnoozed_cost = steps.load(Ordering::Relaxed);

        db.execute(
            "DELETE FROM message_recipient_states WHERE organization_id = ?1
              AND employee_id = ?2 AND origin_sequence > 40",
            params![ORG, VIEWER],
        )
        .unwrap();
        steps.store(0, Ordering::Relaxed);
        let headers = mailbox::headers(&db, ORG, view).unwrap();
        assert!(headers
            .into_iter()
            .map(|header| header.id)
            .eq([message_id(40), message_id(39)]));
        let mailbox_cost = steps.swap(0, Ordering::Relaxed);

        db.execute(
            "UPDATE messages SET sender_employee_id = ?3 WHERE organization_id = ?1 AND conversation_id = ?2",
            params![ORG, conv, VIEWER],
        )
        .unwrap();
        let refresh_senders = "UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = ?1 AND message_id IN
                (SELECT id FROM messages WHERE organization_id = ?1 AND conversation_id = ?2)";
        db.execute(refresh_senders, params![ORG, conv]).unwrap();
        db.execute(
            "INSERT INTO conversation_read_markers
                (organization_id, conversation_id, viewer_employee_id, read_at, last_read_message_id)
             SELECT organization_id, conversation_id, ?3, created_at, message_id
               FROM messaging_history_order WHERE organization_id = ?1 AND conversation_id = ?2
               ORDER BY created_at, local_seq, message_id LIMIT 1",
            params![ORG, conv, VIEWER],
        )
        .unwrap();
        let new_count = || {
            let summaries =
                activity::conversation_activity(&db, ORG, &conversations, &viewer).unwrap();
            summaries[&conversations[0]].new_message_count
        };
        steps.store(0, Ordering::Relaxed);
        assert_eq!(new_count(), 0);
        let self_history_cost = steps.load(Ordering::Relaxed);

        db.execute(
            "UPDATE messages SET sender_kind = 'office', sender_employee_id = NULL, sender_office_id = ?3
              WHERE organization_id = ?1 AND id = ?2",
            params![ORG, message_id(size), OFFICE],
        )
        .unwrap();
        db.execute(refresh_senders, params![ORG, conv]).unwrap();
        steps.store(0, Ordering::Relaxed);
        assert_eq!(new_count(), 1);
        costs.push([
            sender_cost,
            unsnoozed_cost,
            mailbox_cost,
            self_history_cost,
            steps.load(Ordering::Relaxed),
        ]);

        db.execute(
            "UPDATE conversation_read_markers SET last_read_message_id = NULL
              WHERE organization_id = ?1 AND conversation_id = ?2 AND viewer_employee_id = ?3",
            params![ORG, conv, VIEWER],
        )
        .unwrap();
        assert_eq!(new_count(), 1);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large < small + 1_500, "{costs:?}");
    }
}

#[test]
fn messaging_write_layout_preserves_deferred_reference_checks() {
    let (db, _dir) = fixture(1);
    let flag = || -> i64 {
        db.pragma_query_value(None, "defer_foreign_keys", |row| row.get(0))
            .unwrap()
    };
    let schemas = db
        .prepare("SELECT sql FROM sqlite_schema WHERE type = 'table' AND sql LIKE '%REFERENCES%'")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(!schemas.is_empty());
    for schema in schemas {
        assert_eq!(
            schema.matches("REFERENCES").count(),
            schema.matches("DEFERRABLE INITIALLY DEFERRED").count()
                + schema.matches("REFERENCES messaging_organizations").count(),
            "{schema}"
        );
    }

    super::begin_write(&db).unwrap();
    assert_eq!(flag(), 0);
    let new_org = "01900000-0000-7000-8000-0000000000ff";
    let missing_parent = db.execute(
        "INSERT INTO messaging_teams (organization_id, id) VALUES (?1, ?2)",
        params![new_org, VIEWER],
    );
    assert!(matches!(
        missing_parent,
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    ));
    super::mirror::ensure_team(&db, new_org, VIEWER).unwrap();
    db.execute(
        "INSERT INTO messaging_mailbox_participants
           (organization_id, participant_id, wire_seq, message_id, thread_id)
         VALUES (?1, ?2, 1, ?3, ?3)",
        params![ORG, VIEWER, "01900000-0000-7000-8000-000000000001"],
    )
    .unwrap();
    assert!(db.execute_batch("COMMIT").is_err());
    db.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn marked_activity_seeks_past_older_messages_at_the_same_timestamp() {
    let viewer = Id::parse(VIEWER).unwrap();
    let conversations = [conversation_ids().remove(0)];
    let conv = conversations[0].as_str();
    let mut costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET sender_kind = 'office', sender_employee_id = NULL,
               sender_office_id = ?3, created_at = '2026-01-01T00:00:00Z'
             WHERE organization_id = ?1 AND conversation_id = ?2",
            params![ORG, conv, OFFICE],
        )
        .unwrap();
        db.execute(
            "UPDATE messaging_local_meta SET local_seq = local_seq
              WHERE organization_id = ?1 AND message_id IN
                (SELECT id FROM messages WHERE organization_id = ?1 AND conversation_id = ?2)",
            params![ORG, conv],
        )
        .unwrap();
        db.execute(
            "INSERT INTO conversation_read_markers
                (organization_id, conversation_id, viewer_employee_id, read_at, last_read_message_id)
             SELECT organization_id, conversation_id, ?3, created_at, message_id
               FROM messaging_history_order WHERE organization_id = ?1 AND conversation_id = ?2
               ORDER BY created_at DESC, local_seq DESC, message_id DESC LIMIT 1 OFFSET 1",
            params![ORG, conv, VIEWER],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let result = activity::conversation_activity(&db, ORG, &conversations, &viewer).unwrap();
        assert_eq!(result[&conversations[0]].new_message_count, 1);
        costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(costs[0] > 0 && costs[1] < costs[0] + 1_500, "{costs:?}");
}

#[test]
fn page_statement_counts_do_not_grow_with_message_history() {
    let mut counts = Vec::new();
    let viewer = Id::parse(VIEWER).unwrap();
    let conv = conversation_ids().remove(0);
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE messages SET kind = 'handoff' WHERE organization_id = ?1",
            [ORG],
        )
        .unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        let trace = Arc::clone(&counter);
        let statements = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&statements);
        db.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |event: rusqlite::trace::TraceEvent<'_>| {
                trace.fetch_add(1, Ordering::Relaxed);
                if let rusqlite::trace::TraceEvent::Stmt(stmt, _) = event {
                    captured.lock().unwrap().push(stmt.expanded_sql().unwrap());
                }
            }),
        )
        .unwrap();
        let history = history::page(
            &db,
            ORG,
            &conv,
            ConversationMessageFilter::default(),
            true,
            20,
        )
        .unwrap();
        let history_count = counter.swap(0, Ordering::Relaxed);
        assert_eq!(history.len(), 20);
        assert_eq!(
            inbox::page(&db, ORG, &viewer, unread_page()).unwrap().len(),
            20
        );
        let inbox_count = counter.swap(0, Ordering::Relaxed);
        assert!(inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner: &viewer,
                from: None,
                urgent_only: false,
                after_seq: None,
                now_utc: NOW,
            },
        )
        .unwrap()
        .current
        .is_some());
        let peek_count = counter.swap(0, Ordering::Relaxed);
        assert_eq!(inbox::owner_page(&db, ORG, &viewer, 20).unwrap().len(), 20);
        let owner_count = counter.swap(0, Ordering::Relaxed);
        assert_eq!(inbox::owner_page(&db, ORG, &viewer, 41).unwrap().len(), 40);
        let sparse_owner_count = counter.swap(0, Ordering::Relaxed);
        let mut active = 0;
        inbox::visit_notification_deliveries(
            &db,
            ORG,
            &viewer,
            SnoozeWakeQuery {
                after_task: false,
                now_ms: Some(1_795_910_400_000),
            },
            false,
            "9999-12-31T23:59:59Z",
            &mut |_| active += 1,
        )
        .unwrap();
        assert_eq!(active, 40);
        let active_count = counter.swap(0, Ordering::Relaxed);
        assert_eq!(
            activity::conversation_activity(&db, ORG, &conversation_ids(), &viewer)
                .unwrap()
                .len(),
            20
        );
        let summary_count = counter.load(Ordering::Relaxed);
        counts.push((
            history_count,
            inbox_count,
            peek_count,
            owner_count,
            sparse_owner_count,
            active_count,
            summary_count,
        ));
        let statements = std::mem::take(&mut *statements.lock().unwrap());
        for sql in statements {
            let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let lines = statement
                .query_map([], |row| row.get::<_, String>(3))
                .unwrap();
            for line in lines {
                let line = line.unwrap();
                let scanned_table = line
                    .strip_prefix("SCAN ")
                    .and_then(|rest| rest.split_whitespace().next());
                assert!(
                    !matches!(
                        scanned_table,
                        Some("m" | "s" | "messages" | "message_recipient_states")
                    ),
                    "{line}: {sql}"
                );
            }
        }
    }
    // Peek reads deadline bounds, live and expired keys, one live delivery, and its attachments.
    assert_eq!(counts, [(2, 2, 5, 2, 3, 1, 1); 2]);
}

#[test]
fn unread_peek_after_seq_orders_by_wire_seq_and_uses_wire_sequence_index() {
    let viewer = Id::parse(VIEWER).unwrap();
    let (db, _dir) = fixture(20);
    // Mark two messages unread and invert their wire_seq relative to origin_sequence to simulate
    // multi-office replication arrival order: origin_sequence 1 arrives at wire_seq 200,
    // origin_sequence 2 arrives earlier at wire_seq 150.
    db.execute(
        "UPDATE message_recipient_states SET state = 'read'
          WHERE organization_id = ?1 AND employee_id = ?2",
        params![ORG, VIEWER],
    )
    .unwrap();
    db.execute(
        "UPDATE message_recipient_states SET state = 'unread'
          WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence IN (1, 2, 3)",
        params![ORG, VIEWER],
    )
    .unwrap();
    let id_for = |origin_seq: i64| -> String {
        db.query_row(
            "SELECT id FROM messages WHERE organization_id = ?1 AND origin_sequence = ?2",
            params![ORG, origin_seq],
            |row| row.get(0),
        )
        .unwrap()
    };
    let id1 = id_for(1);
    let id2 = id_for(2);
    let id3 = id_for(3);
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 200
          WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, id1],
    )
    .unwrap();
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 150
          WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, id2],
    )
    .unwrap();
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 120
          WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, id3],
    )
    .unwrap();
    // Mark message 3 (wire_seq 120) already expired so `after_seq: Some(0)` skips it for `current`
    // while still reporting it in `expired_ids`.
    db.execute(
        "UPDATE messages SET expires_at = '2020-01-01T00:00:00.000Z', ttl_ms = 0
          WHERE organization_id = ?1 AND id = ?2",
        params![ORG, id3],
    )
    .unwrap();

    let peek = |after_seq: Option<u64>| {
        inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner: &viewer,
                from: None,
                urgent_only: false,
                after_seq,
                now_utc: NOW,
            },
        )
        .unwrap()
    };

    // Starting at after_seq = Some(0) must return wire_seq 150 first (never jumping to 200),
    // skip expired wire_seq 120, and report id3 in expired_ids.
    let first = peek(Some(0));
    assert_eq!(first.current.as_ref().map(|d| d.local_seq), Some(150));
    assert_eq!(
        first.current.as_ref().map(|d| d.message.id.as_str()),
        Some(id2.as_str())
    );
    assert!(first.expired_ids.iter().any(|id| id.as_str() == id3));

    // Advancing the cursor to 150 returns wire_seq 200 without skipping anything.
    let second = peek(Some(150));
    assert_eq!(second.current.as_ref().map(|d| d.local_seq), Some(200));
    assert_eq!(
        second.current.as_ref().map(|d| d.message.id.as_str()),
        Some(id1.as_str())
    );

    // Advancing the cursor to 200 returns None.
    assert!(peek(Some(200)).current.is_none());

    // Office-sent messages (`sender_employee_id IS NULL`) match `from: Some("office")` via
    // `messaging_recipient_unread_sender_wire`.
    db.execute(
        "UPDATE messages SET sender_kind = 'office', sender_office_id = ?2, sender_employee_id = NULL
          WHERE organization_id = ?1 AND id = ?3",
        params![ORG, OFFICE, id1],
    )
    .unwrap();
    db.execute(
        "UPDATE messaging_local_meta SET local_seq = 200
          WHERE organization_id = ?1 AND message_id = ?2",
        params![ORG, id1],
    )
    .unwrap();
    let office_msg = inbox::peek(
        &db,
        &unread::UnreadPeekQuery {
            scope: ORG,
            employee: &viewer,
            owner: &viewer,
            from: Some(org_proto::msg::OFFICE_SENDER),
            urgent_only: false,
            after_seq: Some(0),
            now_utc: NOW,
        },
    )
    .unwrap();
    assert_eq!(
        office_msg.current.as_ref().map(|d| d.message.id.as_str()),
        Some(id1.as_str())
    );

    // Confirm EXPLAIN QUERY PLAN seeks `messaging_recipient_state_wire` (and
    // `messaging_recipient_unread_sender_wire` with `--from`) with no table SCAN or temp sort.
    let plan: Vec<String> = db
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT r.message_id
               FROM messaging_recipient_order r INDEXED BY messaging_recipient_state_wire
               JOIN message_recipient_states s
                 ON s.organization_id = r.organization_id
                AND s.message_id = r.message_id
                AND s.employee_id = r.employee_id
               JOIN messages m
                 ON m.organization_id = r.organization_id
                AND m.id = r.message_id
              WHERE r.organization_id = ?1
                AND r.employee_id = ?2
                AND r.state = 'unread'
                AND r.wire_seq > ?3
              ORDER BY r.wire_seq ASC, r.message_id ASC
              LIMIT 1",
        )
        .unwrap()
        .query_map(params![ORG, VIEWER, 150_i64], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let joined = plan.join(" | ");
    assert!(
        joined.contains("messaging_recipient_state_wire"),
        "{joined}"
    );
    assert!(!joined.contains("TEMP B-TREE"), "{joined}");
    assert!(!joined.contains("SCAN "), "{joined}");

    let sender_plan: Vec<String> = db
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT r.message_id
               FROM messaging_recipient_order r INDEXED BY messaging_recipient_unread_sender_wire
               JOIN message_recipient_states s
                 ON s.organization_id = r.organization_id
                AND s.message_id = r.message_id
                AND s.employee_id = r.employee_id
               JOIN messages m
                 ON m.organization_id = r.organization_id
                AND m.id = r.message_id
              WHERE r.organization_id = ?1
                AND r.employee_id = ?2
                AND r.state = 'unread'
                AND r.sender_employee_id = ?4
                AND r.wire_seq > ?3
              ORDER BY r.wire_seq ASC, r.message_id ASC
              LIMIT 1",
        )
        .unwrap()
        .query_map(params![ORG, VIEWER, 0_i64, ""], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let sender_joined = sender_plan.join(" | ");
    assert!(
        sender_joined.contains("messaging_recipient_unread_sender_wire"),
        "{sender_joined}"
    );
    assert!(!sender_joined.contains("TEMP B-TREE"), "{sender_joined}");
    assert!(!sender_joined.contains("SCAN "), "{sender_joined}");
}

#[test]
fn unread_peek_after_seq_zero_seeks_recipient_index_at_scale() {
    let viewer = Id::parse(VIEWER).unwrap();
    let mut empty_costs = Vec::new();
    let mut tail_costs = Vec::new();
    for size in [400, 10_000] {
        let (mut db, _dir) = fixture(size);
        db.execute(
            "UPDATE message_recipient_states SET state = 'read'
              WHERE organization_id = ?1 AND employee_id = ?2",
            params![ORG, VIEWER],
        )
        .unwrap();
        let steps = profile_steps(&mut db);
        let empty = inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner: &viewer,
                from: None,
                urgent_only: false,
                after_seq: Some(0),
                now_utc: NOW,
            },
        )
        .unwrap();
        assert!(empty.current.is_none());
        empty_costs.push(steps.swap(0, Ordering::Relaxed));

        // Mark only the very last message unread and seek from `after_seq = Some(0)`.
        db.execute(
            "UPDATE message_recipient_states SET state = 'unread'
              WHERE organization_id = ?1 AND employee_id = ?2 AND origin_sequence = ?3",
            params![ORG, VIEWER, size],
        )
        .unwrap();
        let tail = inbox::peek(
            &db,
            &unread::UnreadPeekQuery {
                scope: ORG,
                employee: &viewer,
                owner: &viewer,
                from: None,
                urgent_only: false,
                after_seq: Some(0),
                now_utc: NOW,
            },
        )
        .unwrap();
        assert_eq!(
            tail.current.as_ref().map(|d| d.local_seq),
            Some(u64::try_from(size).unwrap())
        );
        tail_costs.push(steps.load(Ordering::Relaxed));
    }
    assert!(
        empty_costs[0] > 0 && empty_costs[1] < empty_costs[0] + 500,
        "empty inbox after_seq=0 must stay O(log N): {empty_costs:?}"
    );
    assert!(
        tail_costs[0] > 0 && tail_costs[1] < tail_costs[0] + 500,
        "sparse tail unread after_seq=0 must stay O(log N): {tail_costs:?}"
    );
}

#[test]
fn peek_and_reply_for_ask_hydrate_message_attachments() {
    let viewer = Id::parse(VIEWER).unwrap();
    let (db, _dir) = fixture(25);
    let ask_id = format!("01900000-0000-7000-8000-{:012x}", 1001);
    let reply_id = format!("01900000-0000-7000-8000-{:012x}", 1021);
    let att_id = "0193a5c0-0000-7000-8000-000000000901";
    let reply_att_id = "0193a5c0-0000-7000-8000-000000000902";

    db.execute(
        "UPDATE message_recipient_states SET state = 'read'
          WHERE organization_id = ?1 AND employee_id = ?2",
        params![ORG, VIEWER],
    )
    .unwrap();
    db.execute(
        "UPDATE message_recipient_states SET state = 'unread'
          WHERE organization_id = ?1 AND employee_id = ?2 AND message_id = ?3",
        params![ORG, VIEWER, ask_id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message_attachments
            (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256,
             filename, title, artifact_status, uploaded_by_employee_id)
         VALUES (?1, ?2, ?3, 'sha256:aa', 'image/png', 128,
                 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                 'shot.png', 'Shot', 'final', ?4)",
        params![ORG, ask_id, att_id, SENDER],
    )
    .unwrap();

    let peeked = inbox::peek(
        &db,
        &unread::UnreadPeekQuery {
            scope: ORG,
            employee: &viewer,
            owner: &viewer,
            from: None,
            urgent_only: false,
            after_seq: None,
            now_utc: NOW,
        },
    )
    .unwrap();
    let current = peeked.current.expect("peeked unread delivery");
    assert_eq!(current.message.id, ask_id);
    assert_eq!(current.message.attachments.len(), 1);
    assert_eq!(current.message.attachments[0].id, att_id);

    // Wire `reply_id` (already authored by SENDER, delivered to VIEWER) as a reply to `ask_id`
    // (authored by VIEWER) and attach a file.
    db.execute(
        "UPDATE messages SET sender_employee_id = ?3 WHERE organization_id = ?1 AND id = ?2",
        params![ORG, ask_id, VIEWER],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET reply_to_message_id = ?3 WHERE organization_id = ?1 AND id = ?2",
        params![ORG, reply_id, ask_id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message_attachments
            (organization_id, message_id, id, content_ref, media_type, byte_count, content_sha256,
             filename, title, artifact_status, uploaded_by_employee_id)
         VALUES (?1, ?2, ?3, 'sha256:bb', 'text/csv', 64,
                 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
                 'reply.csv', 'Reply', 'final', ?4)",
        params![ORG, reply_id, reply_att_id, SENDER],
    )
    .unwrap();

    let found = mailbox::reply_for_ask(&db, ORG, &ask_id, SENDER)
        .unwrap()
        .expect("reply for ask");
    assert_eq!(found.message.id, reply_id);
    assert_eq!(found.message.attachments.len(), 1);
    assert_eq!(found.message.attachments[0].id, reply_att_id);
}
