//! MemoryEngine `FamilyTable` implementation for [`MessagingRead`] and [`MessagingWrite`].

mod resume;

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
};

use org_proto::msg::{MessageHeader, MessageLifecycleState, KIND_DELIVERY_FAILED, OFFICE_SENDER};
use org_store::{
    testkit::{FamilyTable, MemorySnapshot, MemoryTx},
    EngineError, Id,
};

use super::{
    ports::{
        compare_snoozed, BoundMessageFile, ChannelOrigin, ChannelWatchQuery, ConversationActivity,
        ConversationMessageFilter, InboxDelivery, InboxQuery, MailboxMessage, MessagePosition,
        MessagingRead, MessagingWrite, SequencedMessage, ThreadActivity,
    },
    records::{
        ConversationPreferenceRecord, ConversationReadMarkerRecord, ConversationRecord,
        MessageReactionRecord, MessageRecord, ParticipantAnswerFile, RecipientStateRecord,
    },
};

#[derive(Clone, Default, Debug)]
pub struct MessagingTables {
    conversations: BTreeMap<Id, ConversationRecord>,
    messages: BTreeMap<String, (u64, MessageRecord)>,
    recipient_states: BTreeMap<(String, Id), RecipientStateRecord>,
    read_markers: BTreeMap<(Id, Id), ConversationReadMarkerRecord>,
    preferences: BTreeMap<(Id, Id), Vec<ConversationPreferenceRecord>>,
    reactions: BTreeMap<(String, Id), Vec<MessageReactionRecord>>,
    answers: BTreeMap<(String, Id), ParticipantAnswerFile>,
    max_local_seq: u64,
}

impl MessagingTables {
    fn first_recipient(&self, message_id: &str) -> Option<&RecipientStateRecord> {
        self.recipient_states
            .values()
            .find(|state| state.message_id == message_id)
    }

    fn mailbox_message(&self, message_id: &str) -> Option<MailboxMessage> {
        let (seq, message) = self.messages.get(message_id)?;
        Some(MailboxMessage {
            message: message.clone(),
            first_recipient: self.first_recipient(message_id).cloned(),
            local_seq: *seq,
        })
    }

    fn mailbox_reply_for_ask(&self, message_id: &str, responder: &str) -> Option<MailboxMessage> {
        let (_, ask) = self.messages.get(message_id)?;
        let asker = ask
            .sender_employee_id
            .as_ref()
            .map_or(OFFICE_SENDER, Id::as_str);
        let (_, reply) = self
            .messages
            .values()
            .filter(|(_, msg)| {
                let sender = msg
                    .sender_employee_id
                    .as_ref()
                    .map_or(OFFICE_SENDER, Id::as_str);
                msg.reply_to_message_id.as_deref() == Some(message_id)
                    && (sender == responder
                        || sender == OFFICE_SENDER && msg.kind == KIND_DELIVERY_FAILED)
                    && self
                        .first_recipient(&msg.id)
                        .is_some_and(|state| state.employee_id.as_str() == asker)
            })
            .min_by(|(seq_a, a), (seq_b, b)| {
                (seq_a, &a.created_at, &a.id).cmp(&(seq_b, &b.created_at, &b.id))
            })?;
        self.mailbox_message(&reply.id)
    }

    fn active_deliveries(&self, employee_id: &Id) -> impl Iterator<Item = InboxDelivery> + '_ {
        let employee_id = employee_id.clone();
        self.recipient_states
            .values()
            .filter(move |s| {
                s.employee_id == employee_id
                    && matches!(
                        s.state,
                        MessageLifecycleState::Unread | MessageLifecycleState::Snoozed
                    )
            })
            .filter_map(|state| {
                let (seq, msg) = self.messages.get(&state.message_id)?;
                Some(InboxDelivery {
                    delivery: state.clone(),
                    message: msg.clone(),
                    local_seq: *seq,
                })
            })
    }

    fn peek_unread(
        &self,
        employee_id: &Id,
        owner: &Id,
        from: Option<&str>,
        urgent_only: bool,
        after_seq: Option<u64>,
        now_utc: &str,
    ) -> super::ports::UnreadPeek {
        use org_proto::msg::{is_urgent, OFFICE_SENDER};

        let mut rows: Vec<_> = self
            .active_deliveries(employee_id)
            .filter(|row| {
                let sender = row
                    .message
                    .sender_employee_id
                    .as_ref()
                    .map(Id::as_str)
                    .unwrap_or(OFFICE_SENDER);
                row.delivery.state == MessageLifecycleState::Unread
                    && (row.delivery.delivered_because
                        != org_proto::chat::DeliveredBecause::Announcement
                        || (sender == owner.as_str()
                            && row.message.priority == org_proto::msg::MessagePriority::Urgent))
                    && from.is_none_or(|f| f == sender)
                    && (!urgent_only || is_urgent(&row.message.kind, row.message.priority))
            })
            .collect();
        rows.sort_by(|a, b| {
            (a.delivery.origin_sequence, &a.message.id)
                .cmp(&(b.delivery.origin_sequence, &b.message.id))
        });
        let now_ms = crate::time::parse_rfc3339_ms(now_utc);
        let mut result = super::ports::UnreadPeek::default();
        for row in rows {
            let expired = !row.delivery.expired_waiting_person
                && row.message.expires_at.as_deref().is_some_and(|at| {
                    let skew = (row.message.ttl_ms.unwrap_or(0) / 4).min(2_000);
                    match (crate::time::parse_rfc3339_ms(at), now_ms) {
                        (Some(at), Some(now)) => now >= at.saturating_add(skew),
                        _ => true,
                    }
                });
            if expired {
                if result.expired_ids.len() < 100 {
                    result.expired_ids.push(row.message.id);
                }
            } else if let Some(seq) = after_seq {
                if row.local_seq > seq
                    && result.current.as_ref().is_none_or(|cur| {
                        (row.local_seq, &row.message.id) < (cur.local_seq, &cur.message.id)
                    })
                {
                    result.current = Some(row);
                }
            } else if result.current.is_none() {
                result.current = Some(row);
            }
        }
        result
    }

    fn mailbox_headers(&self, query: super::ports::MailboxHeaderQuery<'_>) -> Vec<MessageHeader> {
        let mut first_states = BTreeMap::new();
        for state in self
            .recipient_states
            .values()
            .filter(|s| query.inbox.is_none_or(|id| *id == s.employee_id))
        {
            first_states
                .entry(state.message_id.as_str())
                .or_insert(state);
        }
        let mut headers = Vec::new();
        for (seq, message) in self.messages.values() {
            let state = first_states.get(message.id.as_str()).copied();
            if query.inbox.is_some() && state.is_none() {
                continue;
            }
            let header = super::features::to_wire_header(message, state, *seq);
            let matches_scope = if query.inbox.is_some() {
                query
                    .sender
                    .is_none_or(|sender| header.from_member_id == sender)
            } else {
                query.participant.is_none_or(|p| {
                    header.from_member_id == p.as_str() || header.to_member_id == p.as_str()
                })
            };
            if matches_scope
                && (!query.unread_only || header.state == MessageLifecycleState::Unread)
                && (query.include_snoozed || header.state != MessageLifecycleState::Snoozed)
                && query
                    .thread_id
                    .is_none_or(|thread| header.thread_id == thread)
                && query.cursor.is_none_or(|cursor| header.local_seq < cursor)
            {
                headers.push(header);
            }
        }
        headers.sort_by(|a, b| (b.local_seq, &b.id).cmp(&(a.local_seq, &a.id)));
        headers.truncate(query.limit);
        headers
    }

    fn channel_origins(&self, conversation_id: &Id) -> Vec<ChannelOrigin> {
        let mut heads = BTreeMap::new();
        for (_, m) in self
            .messages
            .values()
            .filter(|(_, m)| m.conversation_id == *conversation_id)
        {
            let head = heads
                .entry((&m.origin_office_id, &m.origin_incarnation))
                .or_insert(0);
            *head = (*head).max(m.origin_sequence);
        }
        heads
            .into_iter()
            .map(|((office, incarnation), sequence)| ChannelOrigin {
                office_id: office.clone(),
                incarnation: incarnation.clone(),
                sequence,
            })
            .collect()
    }

    fn channel_watch_messages(
        &self,
        conversation_id: &Id,
        query: ChannelWatchQuery<'_>,
    ) -> Vec<MessageRecord> {
        let mut context = Vec::new();
        let mut pending: BTreeMap<(&Id, &str), Vec<&MessageRecord>> = BTreeMap::new();
        for (_, m) in self
            .messages
            .values()
            .filter(|(_, m)| m.conversation_id == *conversation_id)
        {
            if m.thread_root_id.is_some() && !m.also_in_channel {
                continue;
            }
            let key = format!("{}:{}", m.origin_office_id, m.origin_incarnation);
            if m.origin_sequence <= query.watermarks.get(&key).copied().unwrap_or_default() {
                context.push(m);
            } else if !query.open_questions.contains(&m.id.as_str()) {
                pending
                    .entry((&m.origin_office_id, &m.origin_incarnation))
                    .or_default()
                    .push(m);
            }
        }
        if pending.is_empty() || query.per_origin_limit == 0 || query.pending_limit == Some(0) {
            return Vec::new();
        }
        context.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
        context.truncate(query.context_limit);
        let prefixes: Vec<_> = pending
            .into_values()
            .map(|mut rows| {
                rows.sort_by_key(|m| (m.origin_sequence, m.id.as_str()));
                rows.truncate(query.per_origin_limit);
                rows
            })
            .collect();
        let counts = match query.pending_limit {
            Some(limit) => super::ports::channel_pending_counts(&prefixes, limit, |a, b| {
                (&a.created_at, &a.origin_office_id, a.origin_sequence, &a.id).cmp(&(
                    &b.created_at,
                    &b.origin_office_id,
                    b.origin_sequence,
                    &b.id,
                ))
            }),
            None => prefixes.iter().map(Vec::len).collect(),
        };
        for (rows, count) in prefixes.into_iter().zip(counts) {
            context.extend(rows.into_iter().take(count));
        }
        context.into_iter().cloned().collect()
    }

    fn inbox_page(&self, employee_id: &Id, query: InboxQuery<'_>) -> Vec<InboxDelivery> {
        let snoozed = query.state == Some(MessageLifecycleState::Snoozed);
        let mut rows: Vec<_> =
            self.recipient_states
                .values()
                .filter(|state| {
                    state.employee_id == *employee_id
                        && query.state.is_none_or(|s| state.state == s)
                        && query.because.is_none_or(|b| state.delivered_because == b)
                })
                .filter_map(|state| {
                    let (local_seq, message) = self.messages.get(&state.message_id)?;
                    let matches =
                        query.sender.is_none_or(|sender| {
                            message.sender_employee_id.as_ref() == Some(sender)
                        }) && query.thread_id.is_none_or(|thread| {
                            message.thread_root_id.as_deref().unwrap_or(&message.id) == thread
                        }) && (snoozed || query.cursor.is_none_or(|before| *local_seq < before))
                            && super::files::admits(query.attachments, &message.attachments)
                            && (!query.exclude_plain_chat
                                || !org_proto::msg::is_plain_chat_kind(&message.kind));
                    matches.then_some((state, local_seq, message))
                })
                .map(|(state, seq, msg)| InboxDelivery {
                    delivery: state.clone(),
                    message: msg.clone(),
                    local_seq: *seq,
                })
                .collect();
        let offset = if snoozed {
            rows.sort_by(compare_snoozed);
            usize::try_from(query.cursor.unwrap_or(0)).unwrap_or(usize::MAX)
        } else {
            rows.sort_by(|a, b| (b.local_seq, &b.message.id).cmp(&(a.local_seq, &a.message.id)));
            0
        };
        rows.into_iter().skip(offset).take(query.limit).collect()
    }

    fn matching_messages<'a>(
        &'a self,
        conversation_id: &'a Id,
        filter: ConversationMessageFilter<'a>,
    ) -> impl Iterator<Item = &'a (u64, MessageRecord)> {
        self.messages.values().filter(move |(seq, msg)| {
            let thread_id = msg.thread_root_id.as_deref().unwrap_or(&msg.id);
            msg.conversation_id == *conversation_id
                && filter.thread_id.is_none_or(|id| thread_id == id)
                && (!filter.top_level_only || thread_id == msg.id || msg.also_in_channel)
                && filter
                    .skip_sender
                    .is_none_or(|sender| msg.sender_employee_id.as_ref() != Some(sender))
                && filter
                    .after_time
                    .is_none_or(|after| msg.created_at.as_str() > after)
                && filter.after_position.is_none_or(|after| {
                    (&msg.created_at, *seq, &msg.id)
                        > (&after.created_at, after.local_seq, &after.id)
                })
                && filter.before_sequence.is_none_or(|before| *seq < before)
                && super::files::admits(filter.attachments, &msg.attachments)
        })
    }

    fn conversation_activity(&self, conversation_id: &Id, viewer: &Id) -> ConversationActivity {
        let marker = self
            .read_markers
            .get(&(conversation_id.clone(), viewer.clone()));
        let position = |local_seq, msg: &MessageRecord| MessagePosition {
            created_at: msg.created_at.clone(),
            local_seq,
            id: msg.id.clone(),
        };
        let anchor = marker
            .and_then(|m| m.last_read_message_id.as_ref())
            .and_then(|id| self.messages.get(id))
            .filter(|(_, m)| m.conversation_id == *conversation_id)
            .map(|(seq, m)| position(*seq, m));
        let deadline = marker.and_then(|m| m.read_at.as_ref());
        let mut latest = None::<MessagePosition>;
        let mut new_message_count = 0;
        for (seq, msg) in self
            .messages
            .values()
            .filter(|(_, m)| m.conversation_id == *conversation_id)
        {
            let key = position(*seq, msg);
            let is_new = match &anchor {
                Some(anchor) => &key > anchor,
                None => deadline.is_none_or(|at| &key.created_at > at),
            };
            if is_new && msg.sender_employee_id.as_ref() != Some(viewer) {
                new_message_count += 1;
            }
            if latest.as_ref().is_none_or(|old| &key > old) {
                latest = Some(key);
            }
        }
        let unread_count = self
            .recipient_states
            .values()
            .filter(|state| {
                state.conversation_id == *conversation_id
                    && state.employee_id == *viewer
                    && state.state == MessageLifecycleState::Unread
            })
            .count() as u64;
        let (last_message_id, last_message_at) = latest.map(|p| (p.id, p.created_at)).unzip();
        ConversationActivity {
            unread_count,
            new_message_count,
            last_read_message_id: marker.and_then(|m| m.last_read_message_id.clone()),
            last_read_at: deadline.cloned(),
            last_message_id,
            last_message_at,
        }
    }

    fn message_file(&self, attachment_id: &str) -> Option<BoundMessageFile> {
        let on_message = self.messages.values().find_map(|(_, m)| {
            let file = m.attachments.iter().find(|a| a.id == attachment_id)?;
            Some(BoundMessageFile {
                message_id: m.id.clone(),
                answerer: None,
                file: file.clone(),
            })
        });
        on_message.or_else(|| {
            self.answers.values().find_map(|answer| {
                let file = answer.attachments.iter().find(|a| a.id == attachment_id)?;
                Some(BoundMessageFile {
                    message_id: answer.message_id.clone(),
                    answerer: Some(answer.employee_id.clone()),
                    file: file.clone(),
                })
            })
        })
    }
}

impl FamilyTable for MessagingTables {
    fn name(&self) -> &'static str {
        "messaging"
    }

    fn clone_box(&self) -> Box<dyn FamilyTable> {
        Box::new(self.clone())
    }

    fn dump(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (k, v) in &self.conversations {
            lines.push(format!(
                "conversation {k} rev={} kind={:?}",
                v.revision, v.kind
            ));
        }
        for (k, (_, v)) in &self.messages {
            lines.push(format!(
                "message {k} conv={} sha={}",
                v.conversation_id, v.content_sha256
            ));
            for a in &v.attachments {
                lines.push(format!(
                    "message_attachment {k} {} {}",
                    a.id, a.content_sha256
                ));
            }
        }
        for ((mid, eid), v) in &self.recipient_states {
            lines.push(format!(
                "recipient_state {mid} {eid} state={:?} gen={} because={:?}",
                v.state, v.triage_generation, v.delivered_because
            ));
        }
        for ((cid, eid), v) in &self.read_markers {
            lines.push(format!(
                "read_marker {cid} {eid} last={:?}",
                v.last_read_message_id
            ));
        }
        for ((mid, eid), v) in &self.reactions {
            lines.push(format!("reactions {mid} {eid} count={}", v.len()));
        }
        for ((mid, eid), v) in &self.answers {
            lines.push(format!(
                "answer {mid} {eid} accepted_by={:?}",
                v.accepted_by
            ));
            for a in &v.attachments {
                lines.push(format!(
                    "answer_attachment {mid} {eid} {} {}",
                    a.id, a.content_sha256
                ));
            }
        }
        lines.sort();
        lines
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

fn read<R: Default>(
    tables: Option<&MessagingTables>,
    query: impl FnOnce(&MessagingTables) -> R,
) -> Result<R, EngineError> {
    Ok(tables.map(query).unwrap_or_default())
}

macro_rules! memory_messaging_read {
    ($($view:ty),+) => {$(
        impl MessagingRead for $view {
            fn conversation(&self, id: &Id) -> Result<Option<ConversationRecord>, EngineError> {
                read(self.table(), |t| t.conversations.get(id).cloned())
            }

            fn conversation_catalog(&self, include_children: bool) -> Result<Vec<ConversationRecord>, EngineError> {
                read(self.table(), |t| t.conversations.values().map(|record| {
                    let mut row = record.clone();
                    if !include_children {
                        row.memberships.clear();
                        row.pins.clear();
                    }
                    row
                }).collect())
            }

            fn active_conversation_memberships(&self, employee: &Id) -> Result<BTreeSet<Id>, EngineError> {
                read(self.table(), |t| t.conversations.values()
                    .filter(|conv| super::auto_channels::active_member(conv, employee))
                    .map(|conv| conv.id.clone())
                    .collect())
            }

            fn load_conversation_children(&self, conversations: &mut [ConversationRecord]) -> Result<(), EngineError> {
                read(self.table(), |t| {
                    for conversation in conversations {
                        if let Some(stored) = t.conversations.get(&conversation.id) {
                            conversation.memberships.clone_from(&stored.memberships);
                            conversation.pins.clone_from(&stored.pins);
                        }
                    }
                })
            }

            fn conversation_activity(
                &self,
                conversation_ids: &[Id],
                viewer: &Id,
            ) -> Result<BTreeMap<Id, ConversationActivity>, EngineError> {
                read(self.table(), |t| conversation_ids.iter()
                    .map(|id| (id.clone(), t.conversation_activity(id, viewer)))
                    .collect())
            }

            fn message_with_local_seq(
                &self, id: &str,
            ) -> Result<Option<(MessageRecord, Option<u64>)>, EngineError> {
                read(self.table(), |t| t.messages.get(id).map(|(seq, m)| (m.clone(), Some(*seq))))
            }

            fn message_conversation(&self, message_id: &str) -> Result<Option<Id>, EngineError> {
                read(self.table(), |t| t.messages.get(message_id).map(|(_, m)| m.conversation_id.clone()))
            }

            fn conversation_message_page(
                &self,
                conversation_id: &Id,
                filter: ConversationMessageFilter<'_>,
                newest: bool,
                limit: usize,
            ) -> Result<Vec<SequencedMessage>, EngineError> {
                read(self.table(), |t| {
                    let mut rows: Vec<_> = t.matching_messages(conversation_id, filter).collect();
                    rows.sort_by(|(seq_a, a), (seq_b, b)| {
                        (&a.created_at, seq_a, &a.id).cmp(&(&b.created_at, seq_b, &b.id))
                    });
                    let start = if newest { rows.len().saturating_sub(limit) } else { 0 };
                    rows.into_iter().skip(start).take(limit).map(|(seq, msg)| SequencedMessage {
                        message: msg.clone(),
                        local_seq: *seq,
                    }).collect()
                })
            }

            fn count_conversation_messages(
                &self,
                conversation_id: &Id,
                filter: ConversationMessageFilter<'_>,
            ) -> Result<u64, EngineError> {
                read(self.table(), |t| t.matching_messages(conversation_id, filter).count() as u64)
            }

            fn inbox_page(&self, employee_id: &Id, query: InboxQuery<'_>) -> Result<Vec<InboxDelivery>, EngineError> {
                read(self.table(), |t| t.inbox_page(employee_id, query))
            }

            fn snoozed_inbox_order(&self, employee_id: &Id, query: InboxQuery<'_>) -> Result<Vec<String>, EngineError> {
                let all = InboxQuery {
                    state: Some(MessageLifecycleState::Snoozed), cursor: None, limit: usize::MAX, ..query
                };
                read(self.table(), |t| {
                    t.inbox_page(employee_id, all).into_iter().map(|row| row.message.id).collect()
                })
            }

            fn owner_inbox_page(&self, owner: &Id, limit: usize) -> Result<Vec<InboxDelivery>, EngineError> {
                let candidates = self.inbox_page(owner, InboxQuery {
                    state: None, because: None, sender: None, thread_id: None, attachments: Default::default(),
                    exclude_plain_chat: false, cursor: None, limit: usize::MAX,
                })?;
                Ok(candidates.into_iter().filter(|row| {
                    let state = row.delivery.state;
                    if super::ask_card::parse_ask_card(&row.message).is_some() {
                        matches!(state, MessageLifecycleState::Unread | MessageLifecycleState::Read)
                            && super::ask_card::is_open_ask_card(self, &row.message)
                    } else {
                        state == MessageLifecycleState::Unread
                            && !org_proto::msg::is_plain_chat_kind(&row.message.kind)
                    }
                }).take(limit).collect())
            }

            fn mailbox_headers(&self, query: super::ports::MailboxHeaderQuery<'_>) -> Result<Vec<MessageHeader>, EngineError> {
                read(self.table(), |t| t.mailbox_headers(query))
            }

            fn mailbox_message(&self, message_id: &str) -> Result<Option<MailboxMessage>, EngineError> {
                read(self.table(), |t| t.mailbox_message(message_id))
            }

            fn mailbox_reply_for_ask(&self, message_id: &str, responder: &str) -> Result<Option<MailboxMessage>, EngineError> {
                read(self.table(), |t| t.mailbox_reply_for_ask(message_id, responder))
            }

            fn message_position(
                &self,
                conversation_id: &Id,
                message_id: Option<&str>,
            ) -> Result<Option<MessagePosition>, EngineError> {
                read(self.table(), |t| {
                    let found = match message_id {
                        Some(mid) => t.messages.get(mid).filter(|(_, m)| m.conversation_id == *conversation_id),
                        None => t.messages.values()
                            .filter(|(_, m)| m.conversation_id == *conversation_id)
                            .max_by(|(seq_a, a), (seq_b, b)| {
                                (&a.created_at, seq_a, &a.id).cmp(&(&b.created_at, seq_b, &b.id))
                            }),
                    };
                    found.map(|(seq, m)| MessagePosition {
                        created_at: m.created_at.clone(),
                        local_seq: *seq,
                        id: m.id.clone(),
                    })
                })
            }

            fn thread_authors(&self, conversation_id: &Id, root_id: &str) -> Result<Vec<Id>, EngineError> {
                read(self.table(), |t| t.messages.values()
                    .map(|(_, m)| m)
                    .filter(|m| m.conversation_id == *conversation_id
                        && (m.id == root_id || m.thread_root_id.as_deref() == Some(root_id)))
                    .filter_map(|m| m.sender_employee_id.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect())
            }

            fn thread_activity(
                &self,
                conversation_id: &Id,
                roots: &[&str],
            ) -> Result<BTreeMap<String, ThreadActivity>, EngineError> {
                read(self.table(), |t| {
                    let mut activity = BTreeMap::new();
                    for (_, msg) in t.messages.values().filter(|(_, m)| m.conversation_id == *conversation_id) {
                        let Some(root) = msg.thread_root_id.as_deref() else { continue };
                        if root == msg.id || !roots.contains(&root) {
                            continue;
                        }
                        let thread = activity.entry(root.to_owned()).or_insert_with(|| ThreadActivity {
                            reply_count: 0,
                            latest_reply_at: msg.created_at.clone(),
                        });
                        thread.reply_count += 1;
                        if msg.created_at > thread.latest_reply_at {
                            thread.latest_reply_at.clone_from(&msg.created_at);
                        }
                    }
                    activity
                })
            }

            fn chat_message_details(
                &self,
                message_ids: &[&str],
            ) -> Result<BTreeMap<String, super::ports::ChatMessageDetails>, EngineError> {
                message_ids.iter().map(|id| Ok((
                    (*id).to_owned(),
                    super::ports::ChatMessageDetails {
                        reactions: self.reactions_for_message(id)?,
                        answer: self.answer_for_message(id)?,
                    },
                ))).collect()
            }

            fn channel_origins(&self, conversation_id: &Id) -> Result<Vec<ChannelOrigin>, EngineError> {
                read(self.table(), |t| t.channel_origins(conversation_id))
            }

            fn channel_watch_messages(
                &self,
                conversation_id: &Id,
                query: ChannelWatchQuery<'_>,
            ) -> Result<Vec<MessageRecord>, EngineError> {
                read(self.table(), |t| t.channel_watch_messages(conversation_id, query))
            }

            fn messages_in_conversation(
                &self,
                conversation_id: &Id,
            ) -> Result<Vec<MessageRecord>, EngineError> {
                read(self.table(), |t| {
                    let mut list: Vec<(u64, MessageRecord)> = t
                        .messages
                        .values()
                        .filter(|(_, m)| m.conversation_id == *conversation_id)
                        .cloned()
                        .collect();
                    list.sort_by(|a, b| {
                        a.1.created_at
                            .cmp(&b.1.created_at)
                            .then_with(|| a.0.cmp(&b.0))
                            .then_with(|| a.1.id.cmp(&b.1.id))
                    });
                    list.into_iter().map(|(_, m)| m).collect()
                })
            }

            fn all_messages(&self) -> Result<Vec<MessageRecord>, EngineError> {
                read(self.table(), |t| {
                    let mut list: Vec<(u64, MessageRecord)> = t.messages.values().cloned().collect();
                    list.sort_by_key(|(seq, _)| *seq);
                    list.into_iter().map(|(_, m)| m).collect()
                })
            }

            fn due_default_ask_ids(&self, office_id: &Id, now_utc: &str) -> Result<Vec<String>, EngineError> {
                read(self.table(), |t| {
                    t.messages.values().filter(|(_, m)| {
                        m.kind == org_proto::msg::KIND_REQUEST
                            && m.origin_office_id == *office_id
                            && super::ask_card::parse_ask_card(m).is_some_and(|c| {
                                !c.required && !c.approval && c.default_at.as_deref().is_some_and(|at| at <= now_utc) && c.questions.iter().all(|q| q.optional || q.default_value.is_some()) && c.questions.iter().any(|q| q.default_value.is_some())
                            })
                            && !t.answers.values().any(|a| a.message_id == m.id && a.answer.is_some())
                    }).map(|(_, m)| m.id.clone()).take(128).collect()
                })
            }

            fn has_reply_kind(&self, message_id: &str, kind: &str) -> Result<bool, EngineError> {
                read(self.table(), |t| {
                    t.messages.values().any(|(_, msg)| {
                        msg.kind == kind && msg.reply_to_message_id.as_deref() == Some(message_id)
                    })
                })
            }

            fn recipient_state(
                &self,
                message_id: &str,
                employee_id: &Id,
            ) -> Result<Option<RecipientStateRecord>, EngineError> {
                read(self.table(), |t| {
                    t.recipient_states
                        .get(&(message_id.to_owned(), employee_id.clone()))
                        .cloned()
                })
            }

            fn recipient_states_for_employee(
                &self,
                employee_id: &Id,
            ) -> Result<Vec<RecipientStateRecord>, EngineError> {
                read(self.table(), |t| {
                    t.recipient_states
                        .values()
                        .filter(|s| s.employee_id == *employee_id)
                        .cloned()
                        .collect()
                })
            }

            fn recipient_states_for_participant(
                &self,
                conversation_id: &Id,
                employee_id: &Id,
            ) -> Result<Vec<RecipientStateRecord>, EngineError> {
                read(self.table(), |t| t.recipient_states.values()
                    .filter(|s| s.employee_id == *employee_id && s.conversation_id == *conversation_id)
                    .cloned()
                    .collect())
            }


            fn recipient_states_for_message(
                &self,
                message_id: &str,
            ) -> Result<Vec<RecipientStateRecord>, EngineError> {
                read(self.table(), |t| {
                    t.recipient_states.values().filter(|state| {
                        state.message_id == message_id
                    }).cloned().collect()
                })
            }

            fn snoozed_recipient_states(&self) -> Result<Vec<RecipientStateRecord>, EngineError> {
                read(self.table(), |t| {
                    t.recipient_states.values().filter(|state| {
                        state.state == MessageLifecycleState::Snoozed && state.snoozed_until.is_some()
                    }).cloned().collect()
                })
            }

            fn claimable_delivery(
                &self,
                employee_id: &Id,
                message_id: Option<&str>,
            ) -> Result<Option<InboxDelivery>, EngineError> {
                read(self.table(), |t| {
                    let delivery = if let Some(id) = message_id {
                        t.recipient_states.get(&(id.to_owned(), employee_id.clone()))?
                    } else {
                        t.recipient_states.values()
                            .filter(|s| s.employee_id == *employee_id && s.state == MessageLifecycleState::Unread)
                            .min_by(|a, b| (a.origin_sequence, &a.message_id).cmp(&(b.origin_sequence, &b.message_id)))?
                    };
                    let (seq, message) = t.messages.get(&delivery.message_id)?;
                    Some(InboxDelivery { delivery: delivery.clone(), message: message.clone(), local_seq: *seq })
                })
            }

            fn visit_notification_deliveries(
                &self,
                employee_id: &Id,
                snoozes: super::ports::SnoozeWakeQuery,
                urgent_only: bool,
                sweep_before_utc: &str,
                visit: &mut dyn FnMut(InboxDelivery),
            ) -> Result<(), EngineError> {
                read(self.table(), |t| {
                    t.active_deliveries(employee_id)
                        .filter(|row| {
                            let st = &row.delivery;
                            if st.state == MessageLifecycleState::Unread {
                                org_proto::msg::is_urgent(&row.message.kind, row.message.priority)
                                    || (!urgent_only && (snoozes.after_task
                                        || (st.triaged_at.is_none()
                                            && row.message.created_at.as_str() < sweep_before_utc)))
                            } else {
                                snoozes.reason(st.snoozed_until.as_deref(), st.snooze_after_task).is_some()
                            }
                        })
                        .for_each(visit)
                })
            }

            fn peek_unread(
                &self,
                employee_id: &Id,
                owner: &Id,
                from: Option<&str>,
                urgent_only: bool,
                after_seq: Option<u64>,
                now_utc: &str,
            ) -> Result<super::ports::UnreadPeek, EngineError> {
                read(self.table(), |t| {
                    t.peek_unread(employee_id, owner, from, urgent_only, after_seq, now_utc)
                })
            }

            fn read_marker(
                &self,
                conversation_id: &Id,
                viewer_employee_id: &Id,
            ) -> Result<Option<ConversationReadMarkerRecord>, EngineError> {
                read(self.table(), |t| {
                    t.read_markers
                        .get(&(conversation_id.clone(), viewer_employee_id.clone()))
                        .cloned()
                })
            }

            fn preferences(
                &self,
                conversation_id: &Id,
                viewer_employee_id: &Id,
            ) -> Result<Vec<ConversationPreferenceRecord>, EngineError> {
                read(self.table(), |t| {
                    t.preferences
                        .get(&(conversation_id.clone(), viewer_employee_id.clone()))
                        .cloned()
                        .unwrap_or_default()
                })
            }

            fn reactions_for_message(
                &self,
                message_id: &str,
            ) -> Result<Vec<MessageReactionRecord>, EngineError> {
                read(self.table(), |t| {
                    t.reactions
                        .iter()
                        .filter(|((mid, _), _)| mid == message_id)
                        .flat_map(|(_, list)| list.iter().cloned())
                        .collect()
                })
            }

            fn answer_for_message(
                &self,
                message_id: &str,
            ) -> Result<Option<ParticipantAnswerFile>, EngineError> {
                read(self.table(), |t| {
                    t.answers
                        .iter()
                        .filter(|((mid, _), _)| mid == message_id)
                        .min_by_key(|(_, ans)| {
                            (
                                !(ans.reason.as_deref() == Some("origin-close")
                                    && ans.answer.is_some()),
                                ans.accepted_at.as_deref().unwrap_or(""),
                                ans.employee_id.as_str(),
                            )
                        })
                        .map(|(_, ans)| ans.clone())
                })
            }

            fn max_origin_sequence(
                &self,
                origin_office_id: &Id,
                origin_incarnation: &str,
            ) -> Result<u64, EngineError> {
                read(self.table(), |t| {
                    t.messages
                        .values()
                        .filter(|(_, m)| {
                            m.origin_office_id == *origin_office_id
                                && m.origin_incarnation == origin_incarnation
                        })
                        .map(|(_, m)| m.origin_sequence)
                        .max()
                        .unwrap_or(0)
                })
            }

            fn max_state_sequence(
                &self,
                owner_office_id: &Id,
                origin_incarnation: &str,
            ) -> Result<u64, EngineError> {
                read(self.table(), |t| {
                    t.recipient_states
                        .values()
                        .filter(|s| {
                            s.owner_office_id == *owner_office_id
                                && s.origin_incarnation == origin_incarnation
                        })
                        .map(|s| s.origin_sequence)
                        .max()
                        .unwrap_or(0)
                })
            }

            fn max_local_seq(&self) -> Result<u64, EngineError> {
                read(self.table(), |t| t.max_local_seq)
            }

            fn message_local_seq(&self, message_id: &str) -> Result<Option<u64>, EngineError> {
                read(self.table(), |t| t.messages.get(message_id).map(|(seq, _)| *seq))
            }

            fn message_file(
                &self,
                attachment_id: &str,
            ) -> Result<Option<BoundMessageFile>, EngineError> {
                read(self.table(), |t| t.message_file(attachment_id))
            }

            fn unread_inbox_summary(
                &self,
                employee_id: &Id,
                limit: usize,
            ) -> Result<org_proto::resume::ResumeInboxSummary, EngineError> {
                read(self.table(), |t| t.unread_inbox_summary(employee_id, limit))
            }

            fn open_asks_for_employee(
                &self,
                employee_id: &Id,
                now_utc: &str,
                caller_is_person: bool,
                limit: usize,
            ) -> Result<Vec<(MessageRecord, bool)>, EngineError> {
                read(self.table(), |t| {
                    t.open_asks_for_employee(employee_id, now_utc, caller_is_person, limit)
                })
            }
        }
    )+};
}

memory_messaging_read!(MemoryTx, MemorySnapshot);

impl MessagingWrite for MemoryTx {
    fn put_conversation(&mut self, record: &ConversationRecord) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables
            .conversations
            .insert(record.id.clone(), record.clone());
        Ok(())
    }

    fn remove_conversation(&mut self, id: &Id) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables.conversations.remove(id);
        Ok(())
    }

    fn put_message(&mut self, record: &MessageRecord, local_seq: u64) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        let seq = tables
            .messages
            .get(&record.id)
            .map_or(local_seq, |(existing, _)| *existing);
        tables.max_local_seq = tables.max_local_seq.max(seq);
        tables
            .messages
            .insert(record.id.clone(), (seq, record.clone()));
        Ok(())
    }

    fn remove_message(&mut self, id: &str) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables.messages.remove(id);
        Ok(())
    }

    fn put_recipient_state(&mut self, record: &RecipientStateRecord) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables.recipient_states.insert(
            (record.message_id.clone(), record.employee_id.clone()),
            record.clone(),
        );
        Ok(())
    }

    fn remove_recipient_states_for_participant(
        &mut self,
        conversation_id: &Id,
        employee_id: &Id,
    ) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables.recipient_states.retain(|_, s| {
            !(s.conversation_id == *conversation_id && s.employee_id == *employee_id)
        });
        Ok(())
    }

    fn put_read_marker(
        &mut self,
        record: &ConversationReadMarkerRecord,
    ) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables.read_markers.insert(
            (
                record.conversation_id.clone(),
                record.viewer_employee_id.clone(),
            ),
            record.clone(),
        );
        Ok(())
    }

    fn put_preferences(
        &mut self,
        conversation_id: &Id,
        viewer_employee_id: &Id,
        prefs: &[ConversationPreferenceRecord],
    ) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        let key = (conversation_id.clone(), viewer_employee_id.clone());
        if prefs.is_empty() {
            tables.preferences.remove(&key);
        } else {
            tables.preferences.insert(key, prefs.to_vec());
        }
        Ok(())
    }

    fn put_participant_reactions(
        &mut self,
        message_id: &str,
        employee_id: &Id,
        reactions: &[MessageReactionRecord],
    ) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        let key = (message_id.to_owned(), employee_id.clone());
        if reactions.is_empty() {
            tables.reactions.remove(&key);
        } else {
            tables.reactions.insert(key, reactions.to_vec());
        }
        Ok(())
    }

    fn put_participant_answer(
        &mut self,
        answer: &ParticipantAnswerFile,
    ) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables.answers.insert(
            (answer.message_id.clone(), answer.employee_id.clone()),
            answer.clone(),
        );
        Ok(())
    }

    fn remove_participant_answer(
        &mut self,
        message_id: &str,
        employee_id: &Id,
    ) -> Result<(), EngineError> {
        let tables: &mut MessagingTables = self.table_mut()?;
        tables
            .answers
            .remove(&(message_id.to_owned(), employee_id.clone()));
        Ok(())
    }
}
