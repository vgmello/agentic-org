//! Reactions and selected answer files for the messages already selected for a history page.

use std::collections::BTreeMap;

use org_office::messaging::{
    ports::ChatMessageDetails,
    records::{parse_reaction, MessageReactionRecord, ParticipantAnswerFile, SCHEMA_VERSION},
};
use org_store::EngineError;
use rusqlite::{Connection, Row};

use super::super::organization::{all, id, number, optional_id, text};
use super::files::attach_page_answer_files;
use super::rows::foreign_col;

pub(super) fn reaction(row: &Row<'_>) -> rusqlite::Result<MessageReactionRecord> {
    let name: String = row.get(3)?;
    Ok(MessageReactionRecord {
        organization_id: id(row, 0)?,
        message_id: row.get(1)?,
        employee_id: id(row, 2)?,
        reaction: parse_reaction(&name).map_err(|_| foreign_col(3, "reaction"))?,
        created_at: row.get(4)?,
    })
}

pub(super) fn answer(row: &Row<'_>) -> rusqlite::Result<ParticipantAnswerFile> {
    let json: Option<String> = row.get(8)?;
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
        answer: json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| foreign_col(8, "answer_json"))?,
        attachments: Vec::new(),
    })
}

pub(super) fn for_page(
    db: &Connection,
    scope: &str,
    ids: &[&str],
) -> Result<BTreeMap<String, ChatMessageDetails>, EngineError> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids = serde_json::to_string(ids).expect("message IDs serialize as strings");
    let args = vec![text(scope), text(&ids)];
    let reactions = all(
        db,
        "SELECT organization_id, message_id, employee_id, reaction, created_at
         FROM message_reactions WHERE organization_id = ?1
           AND message_id IN (SELECT value FROM json_each(?2))
         ORDER BY message_id, created_at, employee_id, reaction",
        args.clone(),
        reaction,
    )?;
    let mut answers = all(
        db,
        "SELECT a.organization_id, a.conversation_id, a.message_id, a.employee_id, a.revision,
                a.accepted_by, a.accepted_at, a.reason, a.answer_json
         FROM json_each(?2) wanted
         JOIN messaging_answers a ON a.organization_id = ?1 AND a.message_id = wanted.value
           AND a.employee_id = (
               SELECT candidate.employee_id FROM messaging_answers candidate
               WHERE candidate.organization_id = ?1 AND candidate.message_id = wanted.value
               ORDER BY CASE WHEN candidate.reason = 'origin-close' AND candidate.answer_json IS NOT NULL
                             THEN 0 ELSE 1 END,
                        coalesce(candidate.accepted_at, ''), candidate.employee_id LIMIT 1
           )",
        args,
        answer,
    )?;
    attach_page_answer_files(db, scope, &mut answers)?;
    let mut details: BTreeMap<String, ChatMessageDetails> = BTreeMap::new();
    for row in reactions {
        details
            .entry(row.message_id.clone())
            .or_default()
            .reactions
            .push(row);
    }
    for row in answers {
        let id = row.message_id.clone();
        details.entry(id).or_default().answer = Some(row);
    }
    Ok(details)
}
