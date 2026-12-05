//! [`MessagingRead`] for the transaction and snapshot views of `messaging.db`.

use std::collections::{BTreeMap, BTreeSet};

use org_store::{EngineError, Id};
use rusqlite::{params, OptionalExtension};

use org_office::messaging::{
    ports::{
        BoundMessageFile, ChannelOrigin, ChannelWatchQuery, ConversationActivity,
        ConversationMessageFilter, InboxDelivery, InboxQuery, MessagePosition, MessagingRead,
        SequencedMessage, ThreadActivity,
    },
    records::{
        parse_mute_mode, parse_reaction, ConversationPreferenceRecord,
        ConversationReadMarkerRecord, ConversationRecord, MessageReactionRecord, MessageRecord,
        ParticipantAnswerFile, RecipientStateRecord, SCHEMA_VERSION,
    },
};

use super::super::{
    failed,
    organization::{all, id, number, one, optional_id, text},
    SqliteSnapshot, SqliteTx,
};

use super::files::{answer_files, attach_attachments, attach_page_files, message_file};
use super::rows::{
    attach_conversation_memberships, attach_conversation_pins, conversation_row, foreign_col,
    message_row, recipient_state_row, MSG_SELECT, STATE_SELECT,
};
use super::MsgView;

macro_rules! sqlite_messaging_read {
    ($($view:ty),+) => {$(
        impl MessagingRead for $view {
            fn conversation(&self, conv_id: &Id) -> Result<Option<ConversationRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let Some(mut conv) = one(
                    db,
                    "SELECT organization_id, id, schema_version, revision, kind, name, auto_scope, \
                     team_id, project_id, archived, created_at FROM conversations \
                     WHERE organization_id = ?1 AND id = ?2",
                    vec![text(scope), text(conv_id.as_str())],
                    conversation_row,
                )? else {
                    return Ok(None);
                };
                let rows = std::slice::from_mut(&mut conv);
                attach_conversation_memberships(db, scope, rows)?;
                attach_conversation_pins(db, scope, rows)?;
                Ok(Some(conv))
            }

            fn conversation_catalog(&self, include_children: bool) -> Result<Vec<ConversationRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let mut rows = all(
                    db,
                    "SELECT organization_id, id, schema_version, revision, kind, name, auto_scope, \
                     team_id, project_id, archived, created_at FROM conversations \
                     WHERE organization_id = ?1 ORDER BY created_at, id",
                    vec![text(scope)],
                    conversation_row,
                )?;
                if include_children {
                    attach_conversation_memberships(db, scope, &mut rows)?;
                    attach_conversation_pins(db, scope, &mut rows)?;
                }
                Ok(rows)
            }

            fn active_conversation_memberships(&self, employee: &Id) -> Result<BTreeSet<Id>, EngineError> {
                let (db, scope) = self.msg_view()?;
                Ok(all(
                    db,
                    "SELECT conversation_id FROM conversation_memberships
                     WHERE organization_id = ?1 AND employee_id = ?2 AND left_at IS NULL",
                    vec![text(scope), text(employee.as_str())],
                    |row| id(row, 0),
                )?.into_iter().collect())
            }

            fn load_conversation_children(&self, conversations: &mut [ConversationRecord]) -> Result<(), EngineError> {
                let (db, scope) = self.msg_view()?;
                attach_conversation_memberships(db, scope, conversations)?;
                attach_conversation_pins(db, scope, conversations)
            }

            fn conversation_activity(
                &self,
                conversation_ids: &[Id],
                viewer: &Id,
            ) -> Result<BTreeMap<Id, ConversationActivity>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::activity::conversation_activity(db, scope, conversation_ids, viewer)
            }

            fn message_with_local_seq(
                &self, msg_id: &str,
            ) -> Result<Option<(MessageRecord, Option<u64>)>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {MSG_SELECT}, lm.local_seq FROM messages m \
                     LEFT JOIN messaging_local_meta lm \
                       ON lm.organization_id = m.organization_id AND lm.message_id = m.id \
                     WHERE m.organization_id = ?1 AND m.id = ?2"
                );
                let point = one(db, &sql, vec![text(scope), text(msg_id)], |row| {
                    let local_seq: Option<i64> = row.get(25)?;
                    Ok((message_row(row)?, local_seq.map(|seq| seq.max(0) as u64)))
                })?;
                let Some((msg, local_seq)) = point else {
                    return Ok(None);
                };
                Ok(Some((attach_attachments(db, scope, msg)?, local_seq)))
            }

            fn message_conversation(&self, message_id: &str) -> Result<Option<Id>, EngineError> {
                let (db, scope) = self.msg_view()?;
                one(db,
                    "SELECT conversation_id FROM messages WHERE organization_id = ?1 AND id = ?2",
                    vec![text(scope), text(message_id)],
                    |row| id(row, 0),
                )
            }

            fn conversation_message_page(
                &self,
                conversation_id: &Id,
                filter: ConversationMessageFilter<'_>,
                newest: bool,
                limit: usize,
            ) -> Result<Vec<SequencedMessage>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::history::page(db, scope, conversation_id, filter, newest, limit)
            }

            fn count_conversation_messages(
                &self,
                conversation_id: &Id,
                filter: ConversationMessageFilter<'_>,
            ) -> Result<u64, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::history::count(db, scope, conversation_id, filter)
            }

            fn inbox_page(&self, employee_id: &Id, query: InboxQuery<'_>) -> Result<Vec<InboxDelivery>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::inbox::page(db, scope, employee_id, query)
            }

            fn snoozed_inbox_order(&self, employee_id: &Id, query: InboxQuery<'_>) -> Result<Vec<String>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::snoozed::order_ids(db, scope, employee_id, query)
            }

            fn owner_inbox_page(&self, owner: &Id, limit: usize) -> Result<Vec<InboxDelivery>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::inbox::owner_page(db, scope, owner, limit)
            }

            fn mailbox_headers(
                &self,
                query: org_office::messaging::ports::MailboxHeaderQuery<'_>,
            ) -> Result<Vec<org_proto::msg::MessageHeader>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::mailbox::headers(db, scope, query)
            }

            fn mailbox_message(
                &self,
                message_id: &str,
            ) -> Result<Option<org_office::messaging::ports::MailboxMessage>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::mailbox::message(db, scope, message_id)
            }

            fn mailbox_reply_for_ask(
                &self,
                message_id: &str,
                responder: &str,
            ) -> Result<Option<org_office::messaging::ports::MailboxMessage>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::mailbox::reply_for_ask(db, scope, message_id, responder)
            }

            fn message_position(
                &self,
                conversation_id: &Id,
                message_id: Option<&str>,
            ) -> Result<Option<MessagePosition>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let mut args = vec![text(scope), text(conversation_id.as_str())];
                let tail = if let Some(mid) = message_id {
                    args.push(text(mid));
                    "AND message_id = ?3"
                } else {
                    "ORDER BY created_at DESC, local_seq DESC, message_id DESC LIMIT 1"
                };
                let sql = format!(
                    "SELECT created_at, local_seq, message_id FROM messaging_history_order \
                     WHERE organization_id = ?1 AND conversation_id = ?2 {tail}"
                );
                one(db, &sql, args, |row| Ok(MessagePosition {
                    created_at: row.get(0)?,
                    local_seq: number(row, 1)?,
                    id: row.get(2)?,
                }))
            }

            fn thread_authors(&self, conversation_id: &Id, root_id: &str) -> Result<Vec<Id>, EngineError> {
                let (db, scope) = self.msg_view()?;
                all(
                    db,
                    "SELECT sender_employee_id FROM messages \
                     WHERE organization_id = ?1 AND conversation_id = ?2 AND id = ?3 \
                       AND sender_employee_id IS NOT NULL \
                     UNION \
                     SELECT sender_employee_id FROM messages \
                     WHERE organization_id = ?1 AND conversation_id = ?2 AND thread_root_id = ?3 \
                       AND sender_employee_id IS NOT NULL",
                    vec![text(scope), text(conversation_id.as_str()), text(root_id)],
                    |row| id(row, 0),
                )
            }

            fn thread_activity(
                &self,
                conversation_id: &Id,
                roots: &[&str],
            ) -> Result<BTreeMap<String, ThreadActivity>, EngineError> {
                if roots.is_empty() {
                    return Ok(BTreeMap::new());
                }
                let (db, scope) = self.msg_view()?;
                let ids = serde_json::to_string(roots).expect("thread roots serialize as strings");
                let rows = all(
                    db,
                    "SELECT thread_root_id, count(*), max(created_at) FROM messages \
                     WHERE organization_id = ?1 AND conversation_id = ?2 \
                       AND thread_root_id IN (SELECT value FROM json_each(?3)) \
                       AND id != thread_root_id GROUP BY thread_root_id",
                    vec![text(scope), text(conversation_id.as_str()), text(&ids)],
                    |row| Ok((row.get(0)?, ThreadActivity {
                        reply_count: number(row, 1)?,
                        latest_reply_at: row.get(2)?,
                    })),
                )?;
                Ok(rows.into_iter().collect())
            }

            fn channel_origins(&self, conversation_id: &Id) -> Result<Vec<ChannelOrigin>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::watcher::origins(db, scope, conversation_id)
            }

            fn chat_message_details(
                &self,
                message_ids: &[&str],
            ) -> Result<BTreeMap<String, org_office::messaging::ports::ChatMessageDetails>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::details::for_page(db, scope, message_ids)
            }

            fn channel_watch_messages(
                &self,
                conversation_id: &Id,
                query: ChannelWatchQuery<'_>,
            ) -> Result<Vec<MessageRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::watcher::candidates(db, scope, conversation_id, query)
            }

            fn messages_in_conversation(
                &self,
                conversation_id: &Id,
            ) -> Result<Vec<MessageRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {MSG_SELECT} FROM messages m \
                     LEFT JOIN messaging_local_meta lm \
                       ON lm.organization_id = m.organization_id AND lm.message_id = m.id \
                     WHERE m.organization_id = ?1 AND m.conversation_id = ?2 \
                     ORDER BY m.created_at, COALESCE(lm.local_seq, 0), m.id"
                );
                let mut rows = all(
                    db,
                    &sql,
                    vec![text(scope), text(conversation_id.as_str())],
                    message_row,
                )?;
                attach_page_files(db, scope, &mut rows)?;
                Ok(rows)
            }

            fn all_messages(&self) -> Result<Vec<MessageRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {MSG_SELECT} FROM messages m \
                     LEFT JOIN messaging_local_meta lm \
                       ON lm.organization_id = m.organization_id AND lm.message_id = m.id \
                     WHERE m.organization_id = ?1 \
                     ORDER BY COALESCE(lm.local_seq, 0), m.created_at, m.id"
                );
                let mut rows = all(db, &sql, vec![text(scope)], message_row)?;
                attach_page_files(db, scope, &mut rows)?;
                Ok(rows)
            }

            fn due_default_ask_ids(&self, office_id: &Id, now_utc: &str) -> Result<Vec<String>, EngineError> {
                let (db, scope) = self.msg_view()?;
                all(
                    db,
                    "SELECT message_id FROM messaging_default_asks
                     WHERE organization_id = ?1 AND origin_office_id = ?2 AND default_at <= ?3
                     ORDER BY default_at, message_id LIMIT 128",
                    vec![text(scope), text(office_id.as_str()), text(now_utc)],
                    |row| row.get(0),
                )
            }

            fn has_reply_kind(&self, message_id: &str, kind: &str) -> Result<bool, EngineError> {
                let (db, scope) = self.msg_view()?;
                db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages \
                     WHERE organization_id = ?1 AND reply_to_message_id = ?2 AND kind = ?3)",
                    params![scope, message_id, kind],
                    |row| row.get(0),
                )
                .map_err(|error| failed(db, "checking for a reply kind", &error))
            }

            fn recipient_state(
                &self,
                message_id: &str,
                employee_id: &Id,
            ) -> Result<Option<RecipientStateRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {STATE_SELECT} FROM message_recipient_states \
                     WHERE organization_id = ?1 AND message_id = ?2 AND employee_id = ?3"
                );
                one(
                    db,
                    &sql,
                    vec![text(scope), text(message_id), text(employee_id.as_str())],
                    recipient_state_row,
                )
            }

            fn recipient_states_for_employee(
                &self,
                employee_id: &Id,
            ) -> Result<Vec<RecipientStateRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {STATE_SELECT} FROM message_recipient_states \
                     WHERE organization_id = ?1 AND employee_id = ?2"
                );
                all(
                    db,
                    &sql,
                    vec![text(scope), text(employee_id.as_str())],
                    recipient_state_row,
                )
            }

            fn recipient_states_for_participant(
                &self,
                conversation_id: &Id,
                employee_id: &Id,
            ) -> Result<Vec<RecipientStateRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {STATE_SELECT} FROM message_recipient_states \
                     WHERE organization_id = ?1 AND conversation_id = ?2 AND employee_id = ?3"
                );
                all(
                    db,
                    &sql,
                    vec![text(scope), text(conversation_id.as_str()), text(employee_id.as_str())],
                    recipient_state_row,
                )
            }


            fn recipient_states_for_message(
                &self,
                message_id: &str,
            ) -> Result<Vec<RecipientStateRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {STATE_SELECT} FROM message_recipient_states \
                     WHERE organization_id = ?1 AND message_id = ?2 ORDER BY employee_id"
                );
                all(db, &sql, vec![text(scope), text(message_id)], recipient_state_row)
            }

            fn snoozed_recipient_states(&self) -> Result<Vec<RecipientStateRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let sql = format!(
                    "SELECT {STATE_SELECT} FROM message_recipient_states \
                     WHERE organization_id = ?1 AND state = 'snoozed' AND snoozed_until IS NOT NULL \
                     ORDER BY message_id, employee_id"
                );
                all(db, &sql, vec![text(scope)], recipient_state_row)
            }

            fn claimable_delivery(
                &self,
                employee_id: &Id,
                message_id: Option<&str>,
            ) -> Result<Option<InboxDelivery>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let Some(mut row) = super::inbox::claimable(db, scope, employee_id, message_id)?
                else {
                    return Ok(None);
                };
                row.message = attach_attachments(db, scope, row.message)?;
                Ok(Some(row))
            }

            fn visit_notification_deliveries(
                &self,
                employee_id: &Id,
                snoozes: org_office::messaging::ports::SnoozeWakeQuery,
                urgent_only: bool,
                sweep_before_utc: &str,
                visit: &mut dyn FnMut(InboxDelivery),
            ) -> Result<(), EngineError> {
                let (db, scope) = self.msg_view()?;
                super::inbox::visit_notification_deliveries(
                    db, scope, employee_id, snoozes, urgent_only, sweep_before_utc, visit,
                )
            }

            fn peek_unread(
                &self,
                employee_id: &Id,
                owner: &Id,
                from: Option<&str>,
                urgent_only: bool,
                after_seq: Option<u64>,
                now_utc: &str,
            ) -> Result<org_office::messaging::ports::UnreadPeek, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::inbox::peek(
                    db,
                    &super::unread::UnreadPeekQuery {
                        scope,
                        employee: employee_id,
                        owner,
                        from,
                        urgent_only,
                        after_seq,
                        now_utc,
                    },
                )
            }

            fn read_marker(
                &self,
                conversation_id: &Id,
                viewer_employee_id: &Id,
            ) -> Result<Option<ConversationReadMarkerRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                one(
                    db,
                    "SELECT organization_id, conversation_id, viewer_employee_id, read_at, last_read_message_id \
                     FROM conversation_read_markers \
                     WHERE organization_id = ?1 AND conversation_id = ?2 AND viewer_employee_id = ?3",
                    vec![
                        text(scope),
                        text(conversation_id.as_str()),
                        text(viewer_employee_id.as_str()),
                    ],
                    |row| {
                        Ok(ConversationReadMarkerRecord {
                            organization_id: id(row, 0)?,
                            conversation_id: id(row, 1)?,
                            viewer_employee_id: id(row, 2)?,
                            read_at: row.get(3)?,
                            last_read_message_id: row.get(4)?,
                        })
                    },
                )
            }

            fn preferences(
                &self,
                conversation_id: &Id,
                viewer_employee_id: &Id,
            ) -> Result<Vec<ConversationPreferenceRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                all(
                    db,
                    "SELECT muted_employee_id, mute_mode FROM conversation_preferences \
                     WHERE organization_id = ?1 AND conversation_id = ?2 AND viewer_employee_id = ?3 \
                     ORDER BY muted_employee_id",
                    vec![
                        text(scope),
                        text(conversation_id.as_str()),
                        text(viewer_employee_id.as_str()),
                    ],
                    |row| {
                        let mode_raw: String = row.get(1)?;
                        let mute_mode =
                            parse_mute_mode(&mode_raw).map_err(|_| foreign_col(1, "mute_mode"))?;
                        Ok(ConversationPreferenceRecord {
                            muted_employee_id: id(row, 0)?,
                            mute_mode,
                        })
                    },
                )
            }

            fn reactions_for_message(
                &self,
                message_id: &str,
            ) -> Result<Vec<MessageReactionRecord>, EngineError> {
                let (db, scope) = self.msg_view()?;
                all(
                    db,
                    "SELECT organization_id, message_id, employee_id, reaction, created_at \
                     FROM message_reactions WHERE organization_id = ?1 AND message_id = ?2 \
                     ORDER BY created_at, employee_id, reaction",
                    vec![text(scope), text(message_id)],
                    |row| {
                        let r_raw: String = row.get(3)?;
                        let reaction =
                            parse_reaction(&r_raw).map_err(|_| foreign_col(3, "reaction"))?;
                        Ok(MessageReactionRecord {
                            organization_id: id(row, 0)?,
                            message_id: row.get(1)?,
                            employee_id: id(row, 2)?,
                            reaction,
                            created_at: row.get(4)?,
                        })
                    },
                )
            }

            fn answer_for_message(
                &self,
                message_id: &str,
            ) -> Result<Option<ParticipantAnswerFile>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let found = one(
                    db,
                    "SELECT organization_id, conversation_id, message_id, employee_id, revision, \
                     accepted_by, accepted_at, reason, answer_json \
                     FROM messaging_answers WHERE organization_id = ?1 AND message_id = ?2 \
                     ORDER BY CASE WHEN reason = 'origin-close' AND answer_json IS NOT NULL THEN 0 ELSE 1 END, \
                     COALESCE(accepted_at, '') ASC, employee_id ASC LIMIT 1",
                    vec![text(scope), text(message_id)],
                    |row| {
                        let ans_raw: Option<String> = row.get(8)?;
                        let answer = ans_raw
                            .as_deref()
                            .map(serde_json::from_str)
                            .transpose()
                            .map_err(|_| foreign_col(8, "answer_json"))?;
                        Ok(ParticipantAnswerFile {
                            schema_version: SCHEMA_VERSION,
                            organization_id: id(row, 0)?,
                            conversation_id: id(row, 1)?,
                            message_id: row.get(2)?,
                            employee_id: id(row, 3)?,
                            revision: number(row, 4)?,
                            accepted_by: optional_id(row, 5)?,
                            accepted_at: row.get(6)?,
                            reason: row.get(7)?,
                            answer,
                            attachments: Vec::new(),
                        })
                    },
                )?;
                let Some(mut answer) = found else {
                    return Ok(None);
                };
                answer.attachments =
                    answer_files(db, scope, &answer.message_id, &answer.employee_id)?;
                Ok(Some(answer))
            }

            fn max_origin_sequence(
                &self,
                origin_office_id: &Id,
                origin_incarnation: &str,
            ) -> Result<u64, EngineError> {
                let (db, scope) = self.msg_view()?;
                let val: Option<i64> = db
                    .prepare_cached(
                        "SELECT MAX(origin_sequence) FROM messages \
                         WHERE organization_id = ?1 AND origin_office_id = ?2 AND origin_incarnation = ?3",
                    )
                    .and_then(|mut s| {
                        s.query_row(
                            params![scope, origin_office_id.as_str(), origin_incarnation],
                            |r| r.get(0),
                        )
                    })
                    .map_err(|e| failed(db, "reading max origin_sequence", &e))?;
                Ok(val.unwrap_or(0).max(0) as u64)
            }

            fn max_state_sequence(
                &self,
                owner_office_id: &Id,
                origin_incarnation: &str,
            ) -> Result<u64, EngineError> {
                let (db, scope) = self.msg_view()?;
                let val: Option<i64> = db
                    .prepare_cached(
                        "SELECT MAX(origin_sequence) FROM message_recipient_states \
                         WHERE organization_id = ?1 AND owner_office_id = ?2 AND origin_incarnation = ?3",
                    )
                    .and_then(|mut s| {
                        s.query_row(
                            params![scope, owner_office_id.as_str(), origin_incarnation],
                            |r| r.get(0),
                        )
                    })
                    .map_err(|e| failed(db, "reading max state origin_sequence", &e))?;
                Ok(val.unwrap_or(0).max(0) as u64)
            }

            fn max_local_seq(&self) -> Result<u64, EngineError> {
                let (db, scope) = self.msg_view()?;
                let val: Option<i64> = db
                    .prepare_cached(
                        "SELECT MAX(local_seq) FROM messaging_local_meta WHERE organization_id = ?1",
                    )
                    .and_then(|mut s| s.query_row([scope], |r| r.get(0)))
                    .map_err(|e| failed(db, "reading max local_seq", &e))?;
                Ok(val.unwrap_or(0).max(0) as u64)
            }

            fn message_local_seq(&self, message_id: &str) -> Result<Option<u64>, EngineError> {
                let (db, scope) = self.msg_view()?;
                let val: Option<i64> = db
                    .prepare_cached(
                        "SELECT local_seq FROM messaging_local_meta \
                         WHERE organization_id = ?1 AND message_id = ?2",
                    )
                    .and_then(|mut s| {
                        s.query_row(params![scope, message_id], |r| r.get(0))
                            .optional()
                    })
                    .map_err(|e| failed(db, "reading message local_seq", &e))?;
                Ok(val.map(|v| v.max(0) as u64))
            }

            fn message_file(
                &self,
                attachment_id: &str,
            ) -> Result<Option<BoundMessageFile>, EngineError> {
                let (db, scope) = self.msg_view()?;
                message_file(db, scope, attachment_id)
            }

            fn unread_inbox_summary(
                &self,
                employee_id: &Id,
                limit: usize,
            ) -> Result<org_proto::resume::ResumeInboxSummary, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::resume::unread_inbox_summary(db, scope, employee_id, limit)
            }

            fn open_asks_for_employee(
                &self,
                employee_id: &Id,
                now_utc: &str,
                caller_is_person: bool,
                limit: usize,
            ) -> Result<Vec<(MessageRecord, bool)>, EngineError> {
                let (db, scope) = self.msg_view()?;
                super::resume::open_asks_for_employee(
                    db,
                    scope,
                    employee_id,
                    now_utc,
                    caller_is_person,
                    limit,
                )
            }
        }
    )+};
}

sqlite_messaging_read!(SqliteTx, SqliteSnapshot);
