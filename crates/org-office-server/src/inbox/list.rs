use super::{collect, Hq, Keyset, Query, Source};
use org_proto::inbox::{InboxItem, InboxKind, InboxListParams, InboxListResult, InboxState};
use org_proto::{ApiError, ErrorCode};

fn invalid() -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, "invalid inbox list parameters")
}

impl Hq {
    pub(crate) fn list(&self, params: InboxListParams) -> Result<InboxListResult, ApiError> {
        let limit = params.limit.unwrap_or(50);
        if !(1..=100).contains(&limit)
            || !matches!(params.state, InboxState::Open | InboxState::Handled)
            || params.kinds.as_ref().is_some_and(|kinds| {
                kinds.is_empty() || kinds.iter().any(|kind| matches!(kind, InboxKind::Unknown))
            })
            || params
                .project
                .as_deref()
                .is_some_and(|id| !org_proto::org::is_valid_id(id))
            || params
                .team
                .as_deref()
                .is_some_and(|id| !org_proto::org::is_valid_id(id))
        {
            return Err(invalid());
        }
        let after = params.cursor.as_deref().map(decode).transpose()?;
        let sources: Vec<&dyn Source> = self.sources.iter().map(|source| source.as_ref()).collect();
        let query = Query {
            state: params.state,
            kinds: params.kinds.as_deref(),
            project: params.project.as_deref(),
            team: params.team.as_deref(),
            after: after.as_ref(),
            has: org_proto::attachments::AttachmentFilter::new(params.has_image, params.has_file),
            limit: limit as usize + 1,
        };
        // The worker reads the organization's committed position (its directory generation)
        // before its sources. If that read fails, retain the last observed position and let
        // each source report its own read failure.
        let org_position = self.list_office.as_ref().and_then(|office| {
            office
                .org_position()
                .inspect_err(|error| {
                    crate::logged("inbox.position", error);
                })
                .ok()
        });
        if let Some(position) = org_position {
            self.clock.observe_org_head(position.seq);
        }
        let as_of = self.clock.as_of();
        let mut result = collect(&sources, &query);
        let more = fit_page(&mut result.items, limit as usize)?;
        let next_cursor = if more {
            result.items.last().map(|item| encode(&Keyset::of(item)))
        } else {
            None
        };
        Ok(InboxListResult {
            items: result.items,
            next_cursor,
            counts: result.totals.counts,
            as_of,
            degraded: result.totals.degraded,
            org_position,
            messaging_position: Default::default(),
        })
    }
}

// Structured questions can be much larger than the summary. Keep a bounded page
// without dropping any question or option ID. Reserve space for the response envelope.
fn fit_page(items: &mut Vec<InboxItem>, limit: usize) -> Result<bool, ApiError> {
    let mut budget = org_proto::MAX_FRAME_BYTES - 32 * 1024;
    let mut count = 0;
    for item in items.iter().take(limit) {
        let bytes = serde_json::to_vec(item)
            .map_err(|_| ApiError::new(ErrorCode::StorageError, "cannot encode inbox item"))?
            .len()
            + 1;
        if bytes > budget {
            break;
        }
        budget -= bytes;
        count += 1;
    }
    if count == 0 && !items.is_empty() {
        return Err(ApiError::new(
            ErrorCode::TooLarge,
            "inbox item exceeds frame limit",
        ));
    }
    let more = items.len() > count;
    items.truncate(count);
    Ok(more)
}

fn encode(key: &Keyset) -> String {
    format!(
        "v1:{}:{}",
        key.created_at_ms
            .map_or_else(|| "-".into(), |time| time.to_string()),
        key.reference
    )
}

fn decode(cursor: &str) -> Result<Keyset, ApiError> {
    let (version, rest) = cursor.split_once(':').ok_or_else(invalid)?;
    let (time, reference) = rest.split_once(':').ok_or_else(invalid)?;
    if version != "v1" || reference.is_empty() {
        return Err(invalid());
    }
    let created_at_ms = if time == "-" {
        None
    } else {
        Some(time.parse().map_err(|_| invalid())?)
    };
    let key = Keyset {
        created_at_ms,
        reference: reference.into(),
    };
    if encode(&key) != cursor {
        return Err(invalid());
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn structured_rows_fit_the_frame_without_losing_questions() {
        let mut item: InboxItem = serde_json::from_value(json!({
            "ref": "office:msg:1", "source": "ask", "kind": "question",
            "summary": "Structured question", "state": "open", "clears": "answered",
            "dismissable": true, "actions": [],
            "questions": (0..8).map(|i| json!({
                "id": format!("q{i}"), "question_type": "choice",
                "prompt": "p".repeat(512),
                "options": (0..6).map(|j| json!({
                    "id": format!("option-{j}"), "label": "l".repeat(128),
                    "description": "d".repeat(512)
                })).collect::<Vec<_>>()
            })).collect::<Vec<_>>()
        }))
        .unwrap();
        item.bound_text();
        let mut items = vec![item.clone(); 100];
        assert!(fit_page(&mut items, 100).unwrap());
        assert!(!items.is_empty());
        assert!(items.len() < 100);
        assert!(items.iter().all(|row| row == &item));
        assert!(serde_json::to_vec(&items).unwrap().len() < org_proto::MAX_FRAME_BYTES - 16 * 1024);
    }
}
