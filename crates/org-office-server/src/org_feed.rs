//! Production [`OrgFeed`] backed by `org_office::Office` (`org-store` committed receipts)
//! with immediate wakeups for `subscribe`, `inbox.changed`, and `/api/v1/events/stream` (`B6`).

use std::sync::Arc;
use std::time::Duration;

use org_office::Office;
use org_proto::org::{OrgChangedData, Position};

pub(crate) use org_federation::FeedWake;

use crate::follow::OrgFeed;

/// [`OrgFeed`] backed by [`Office`] durable receipts (`org_changes_after`) and [`FeedWake`].
pub(crate) struct OfficeOrgFeed {
    office: Arc<Office>,
    wake: Arc<FeedWake>,
}

impl OfficeOrgFeed {
    pub(crate) fn new(office: Arc<Office>, wake: Arc<FeedWake>) -> Self {
        Self { office, wake }
    }
}

impl OrgFeed for OfficeOrgFeed {
    fn head(&self) -> Result<Position, String> {
        self.office
            .org_position()
            .map_err(|e| crate::logged("feed.head", &e))
    }

    fn can_resume_from(&self, after: Position) -> Result<bool, String> {
        self.office
            .can_resume_org_changes(after)
            .map_err(|e| crate::logged("feed.can_resume_from", &e))
    }

    fn changes_after(&self, after: Position, limit: usize) -> Result<Vec<OrgChangedData>, String> {
        if after.epoch != org_proto::org::ORG_FEED_EPOCH {
            return Err(crate::logged(
                "feed.changes_after",
                &org_office::OfficeError::SnapshotRequired,
            ));
        }
        self.office
            .org_changes_after(after.seq, limit)
            .map_err(|e| crate::logged("feed.changes_after", &e))
    }

    fn token(&self) -> u64 {
        self.wake.token()
    }

    fn wait(&self, seen: u64, timeout: Duration) -> u64 {
        self.wake.wait(seen, timeout)
    }
}

#[cfg(test)]
mod tests;
